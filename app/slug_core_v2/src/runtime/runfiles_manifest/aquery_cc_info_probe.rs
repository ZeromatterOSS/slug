//! Observable CcInfo fields from the ordinary retained Cquery and paired Aquery.

use super::{dep_info, fixture};
use crate::runtime::CqueryCommandEvaluation;
use dep_info::{File, FileProofs, PairedAquery, PairedProviderFiles, Verdict, items, text};
use serde_json::{Value, json};
use slug_analysis_v2::ConfiguredNodeKind;
use slug_build_api_v2::{
    AnalysisArtifact, AnalysisValue, AnalysisValueKind, DepsetOrder, ProviderId, ProviderOccurrence,
};
use slug_identity_v2::CanonicalLabel;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

const SECTION: &str = "slug-cc-info-observable-v1";
const MERGE_ORDER_SECTION: &str = "slug-cc-info-observable-merge-order-v2";
const EMPTY_FIELD_SECTION: &str = "slug-cc-info-observable-empty-fields-v3";
const EMPTY_FIELD_FORMATTER_SHA256: &str = "99364c4343afcb3789bab9d1b32fb4f6b7c162118fb7bab0b1a44486f778b503";
const EXTRA_LIBRARY_SOURCE: &str = "@@rules_cc+//cc/private/link:create_extra_link_time_library.bzl";
const MERGE_ORDER_OWNER: &str = "@@//app/slug_reapi_cache_v2:slug_reapi_cache_v2";
const MERGE_ORDER_FORMATTER_SHA256: &str = "198ac1a31616da830ad226d7e5240669a619785f00f24a8ffecfddf5699e2a03";
const PROVIDER: &str = "@@rules_cc+//cc/private:cc_info.bzl%CcInfo";
const SOURCE: &str = "@@rules_cc+//cc/private:cc_info.bzl";
const LINKER_SOURCE: &str = "@@rules_cc+//cc/private/link:create_linker_input.bzl";
const LIB_SOURCE: &str = "@@rules_cc+//cc/private/link:create_library_to_link.bzl";
const FORMATTER_SHA256: &str = "f9c01f41d929849857c448f9c22003146102fc9ecb436444bd624b88a1001a02";
const MAX_WIRE: usize = 1 << 20;
const MAX_MEMBERS: usize = 4096;
const MAX_DECODE_NODES: usize = 65_536;

#[derive(Clone, Copy)]
enum Mode {
    Open,
    One,
    Files,
    FileSet,
    Strings,
    Linkers,
    Libraries,
    Order,
    EmptyLinkstamps,
    EmptySet,
    NoneOnly,
    EmptyExtras,
}

const FIELDS: &[(&str, Mode)] = &[
    ("compilation_context.headers", Mode::FileSet),
    ("compilation_context.validation_artifacts", Mode::FileSet),
    (
        "compilation_context._exporting_module_map_files",
        Mode::FileSet,
    ),
    ("compilation_context._non_code_inputs", Mode::FileSet),
    ("compilation_context._transitive_modules", Mode::FileSet),
    ("compilation_context._transitive_pic_modules", Mode::FileSet),
    ("compilation_context._modules_info_files", Mode::FileSet),
    ("compilation_context._pic_modules_info_files", Mode::FileSet),
    ("compilation_context._module_files", Mode::FileSet),
    ("compilation_context._pic_module_files", Mode::FileSet),
    ("compilation_context.direct_headers", Mode::Files),
    ("compilation_context.direct_public_headers", Mode::Files),
    ("compilation_context.direct_private_headers", Mode::Files),
    ("compilation_context.direct_textual_headers", Mode::Files),
    ("compilation_context.defines", Mode::Strings),
    ("compilation_context.local_defines", Mode::Strings),
    ("compilation_context.includes", Mode::Open),
    ("compilation_context.quote_includes", Mode::Open),
    ("compilation_context.system_includes", Mode::Open),
    ("compilation_context.framework_includes", Mode::Open),
    ("compilation_context.external_includes", Mode::Open),
    ("compilation_context._direct_module_maps", Mode::Open),
    ("compilation_context._exporting_module_maps", Mode::Open),
    ("compilation_context._module_map", Mode::Open),
    (
        "compilation_context._virtual_to_original_headers",
        Mode::Open,
    ),
    ("compilation_context._header_info.header_module", Mode::One),
    (
        "compilation_context._header_info.pic_header_module",
        Mode::One,
    ),
    (
        "compilation_context._header_info.separate_module",
        Mode::One,
    ),
    (
        "compilation_context._header_info.separate_pic_module",
        Mode::One,
    ),
    (
        "compilation_context._header_info.modular_public_headers",
        Mode::Files,
    ),
    (
        "compilation_context._header_info.modular_private_headers",
        Mode::Files,
    ),
    (
        "compilation_context._header_info.textual_headers",
        Mode::Files,
    ),
    (
        "compilation_context._header_info.separate_module_headers",
        Mode::Files,
    ),
    ("compilation_context._header_info.deps", Mode::Open),
    ("_debug_context.files", Mode::FileSet),
    ("_debug_context.pic_files", Mode::FileSet),
    ("linking_context.linker_inputs.core", Mode::Linkers),
    ("linking_context.linker_inputs.order", Mode::Order),
    (
        "linking_context.linker_inputs.linkstamps",
        Mode::EmptyLinkstamps,
    ),
    (
        "linking_context.linker_inputs.private_library_payload",
        Mode::Open,
    ),
    ("linking_context._extra_link_time_libraries", Mode::Open),
    ("_legacy_transitive_native_libraries.core", Mode::Libraries),
    ("_legacy_transitive_native_libraries.order", Mode::Order),
    (
        "_legacy_transitive_native_libraries.private_library_payload",
        Mode::Open,
    ),
    ("dep_info.transitive_noncrates.core", Mode::Linkers),
    ("dep_info.transitive_noncrates.order", Mode::Order),
    (
        "dep_info.transitive_noncrates.linkstamps",
        Mode::EmptyLinkstamps,
    ),
    (
        "dep_info.transitive_noncrates.private_library_payload",
        Mode::Open,
    ),
];
fn field_mode(name: &str, mode: Mode, empty_fields: bool) -> Mode {
    if !empty_fields { return mode; }
    match name {
        "compilation_context.includes"
          | "compilation_context.quote_includes"
          | "compilation_context.system_includes"
          | "compilation_context.framework_includes"
          | "compilation_context.external_includes"
          | "compilation_context._direct_module_maps"
          | "compilation_context._exporting_module_maps"
          | "compilation_context._virtual_to_original_headers"
          | "linking_context.linker_inputs.private_library_payload"
          | "_legacy_transitive_native_libraries.private_library_payload"
          | "dep_info.transitive_noncrates.private_library_payload"
            => Mode::EmptySet,
        "compilation_context._module_map" => Mode::NoneOnly,
        "linking_context._extra_link_time_libraries" => Mode::EmptyExtras,
        _ => mode,
    }
}

const CC_FIELDS: &[&str] = &[
    "_debug_context",
    "_legacy_transitive_native_libraries",
    "compilation_context",
    "linking_context",
];
const COMPILATION_FIELDS: &[&str] = &[
    "_direct_module_maps",
    "_exporting_module_map_files",
    "_exporting_module_maps",
    "_header_info",
    "_module_files",
    "_module_map",
    "_modules_info_files",
    "_non_code_inputs",
    "_pic_module_files",
    "_pic_modules_info_files",
    "_transitive_modules",
    "_transitive_pic_modules",
    "_virtual_to_original_headers",
    "defines",
    "direct_headers",
    "direct_private_headers",
    "direct_public_headers",
    "direct_textual_headers",
    "external_includes",
    "framework_includes",
    "headers",
    "includes",
    "local_defines",
    "quote_includes",
    "system_includes",
    "validation_artifacts",
];
const LINKING_FIELDS: &[&str] = &["_extra_link_time_libraries", "linker_inputs"];
const DEBUG_FIELDS: &[&str] = &["files", "pic_files"];
const LINKER_FIELDS: &[&str] = &[
    "additional_inputs",
    "libraries",
    "linkstamps",
    "owner",
    "user_link_flags",
];
const LIB_FILE_FIELDS: &[&str] = &[
    "static_library",
    "pic_static_library",
    "dynamic_library",
    "interface_library",
    "resolved_symlink_dynamic_library",
    "resolved_symlink_interface_library",
];
const LIB_LIST_FIELDS: &[&str] = &[
    "objects",
    "pic_objects",
    "lto_bitcode_files",
    "pic_lto_bitcode_files",
];
const LIB_BOOL_FIELDS: &[&str] = &[
    "alwayslink",
    "_contains_objects",
    "_disable_whole_archive",
    "_must_keep_debug",
];
const LIB_PRIVATE_FIELDS: &[&str] = &[
    "_library_identifier",
    "_lto_compilation_context",
    "_pic_lto_compilation_context",
    "_shared_non_lto_backends",
    "_pic_shared_non_lto_backends",
];
const KNOWN_FLAGS: &[&str] = &[
    "-pthread",
    "-static",
    "-static-libgcc",
    "-static-libstdc++",
    "-shared",
    "-s",
    "-pie",
    "-no-pie",
    "-rdynamic",
    "-Wl,--gc-sections",
    "-Wl,--as-needed",
    "-Wl,--no-as-needed",
    "-Wl,--no-undefined",
    "-Wl,--start-group",
    "-Wl,--end-group",
    "-Wl,--whole-archive",
    "-Wl,--no-whole-archive",
];

struct Library<'a> {
    singles: Vec<Option<File<'a>>>,
    lists: Vec<Vec<File<'a>>>,
    bits: Vec<bool>,
}
struct Linker<'a> {
    owner: &'a str,
    libraries: Vec<Library<'a>>,
    flags: Vec<&'a str>,
    additional: Vec<File<'a>>,
}
enum Evidence<'a> {
    Open,
    One(Option<File<'a>>),
    Files(Vec<File<'a>>),
    FileSet(DepsetOrder, Vec<File<'a>>),
    Strings(DepsetOrder, Vec<&'a str>),
    Linkers(Vec<Linker<'a>>),
    Libraries(Vec<Library<'a>>),
    Order(DepsetOrder),
    EmptyLinkstamps(usize),
    EmptySet(DepsetOrder),
    NoneValue,
    EmptyExtras,
}

fn members(value: &Value) -> Result<&[Value], &'static str> {
    items(value).and_then(|rows| {
        (rows.len() <= MAX_MEMBERS)
            .then_some(rows)
            .ok_or("CcInfo member limit")
    })
}
fn file(value: &Value) -> Result<File<'_>, &'static str> {
    let row = items(value)?;
    if row.len() != 6 || row[4] != false || row[5] != false {
        return Err("CcInfo regular File required");
    }
    dep_info::file(value)
}
fn files(value: &Value) -> Result<Vec<File<'_>>, &'static str> {
    members(value)?.iter().map(file).collect()
}
fn literal(value: &str) -> bool {
    value.len() <= 4096
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_ -+.=,\"'()/:*".contains(&b))
}
fn safe_flag(value: &str) -> bool {
    if value.len() > 4096 {
        return false;
    }
    KNOWN_FLAGS.contains(&value)
        || value.strip_prefix("-l").is_some_and(|name| {
            name.bytes().any(|b| b.is_ascii_alphanumeric())
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_+-.".contains(&b))
        })
}
fn library(value: &Value) -> Result<Library<'_>, &'static str> {
    let [singles, lists, bits] = items(value)? else {
        return Err("CcInfo library width");
    };
    let (singles, lists, bits) = (items(singles)?, items(lists)?, items(bits)?);
    if singles.len() != LIB_FILE_FIELDS.len()
        || lists.len() != LIB_LIST_FIELDS.len()
        || bits.len() != LIB_BOOL_FIELDS.len()
    {
        return Err("CcInfo library field count");
    }
    Ok(Library {
        singles: singles
            .iter()
            .map(|v| {
                if v.is_null() {
                    Ok(None)
                } else {
                    file(v).map(Some)
                }
            })
            .collect::<Result<_, _>>()?,
        lists: lists.iter().map(files).collect::<Result<_, _>>()?,
        bits: bits.iter().map(dep_info::flag).collect::<Result<_, _>>()?,
    })
}
fn linker(value: &Value) -> Result<Linker<'_>, &'static str> {
    let [owner, libraries, flags, additional] = items(value)? else {
        return Err("CcInfo linker width");
    };
    let owner = text(owner)?;
    if !dep_info::label(owner) {
        return Err("CcInfo linker owner");
    }
    Ok(Linker {
        owner,
        libraries: members(libraries)?
            .iter()
            .map(library)
            .collect::<Result<_, _>>()?,
        flags: members(flags)?
            .iter()
            .map(|v| text(v).and_then(|s| safe_flag(s).then_some(s).ok_or("CcInfo flag role")))
            .collect::<Result<_, _>>()?,
        additional: files(additional)?,
    })
}
fn evidence(mode: Mode, row: &Value) -> Result<Evidence<'_>, &'static str> {
    use Evidence::*;
    Ok(match (mode, items(row)?) {
        (_, [tag]) if tag == "open" => Open,
        (Mode::One, [tag, f]) if tag == "one" => {
            One(if f.is_null() { None } else { Some(file(f)?) })
        }
        (Mode::Files, [tag, values]) if tag == "files" => Files(files(values)?),
        (Mode::FileSet, [tag, order, values]) if tag == "file_set" => {
            FileSet(dep_info::order(order)?, files(values)?)
        }
        (Mode::Strings, [tag, order, values]) if tag == "strings" => Strings(
            dep_info::order(order)?,
            members(values)?
                .iter()
                .map(|v| text(v).and_then(|s| literal(s).then_some(s).ok_or("CcInfo define")))
                .collect::<Result<_, _>>()?,
        ),
        (Mode::Linkers, [tag, values]) if tag == "linkers" => Linkers(
            members(values)?
                .iter()
                .map(linker)
                .collect::<Result<_, _>>()?,
        ),
        (Mode::Libraries, [tag, values]) if tag == "libraries" => Libraries(
            members(values)?
                .iter()
                .map(library)
                .collect::<Result<_, _>>()?,
        ),
        (Mode::Order, [tag, order]) if tag == "order" => Order(dep_info::order(order)?),
        (Mode::EmptyLinkstamps, [tag, count]) if tag == "empty_linkstamps" => EmptyLinkstamps(
            count
                .as_u64()
                .filter(|&n| n <= MAX_MEMBERS as u64)
                .ok_or("CcInfo linkstamp count")? as usize,
        ),
        (Mode::EmptySet, [tag, order]) if tag == "empty_set" =>
            EmptySet(dep_info::order(order)?),
        (Mode::NoneOnly | Mode::EmptyExtras, [tag]) if tag == "none" => NoneValue,
        (Mode::EmptyExtras, [tag]) if tag == "empty_extras" => EmptyExtras,
        _ => return Err("CcInfo field evidence"),
    })
}
impl<'a> Library<'a> {
    fn files(&self) -> impl Iterator<Item = &File<'a>> {
        self.singles
            .iter()
            .flatten()
            .chain(self.lists.iter().flatten())
    }
}
impl<'a> Linker<'a> {
    fn files(&self) -> impl Iterator<Item = &File<'a>> {
        self.libraries
            .iter()
            .flat_map(Library::files)
            .chain(&self.additional)
    }
}
impl<'a> Evidence<'a> {
    fn visit_files<'r>(&'r self, out: &mut Vec<&'r File<'a>>) {
        match self {
            Self::One(Some(file)) => out.push(file),
            Self::Files(files) | Self::FileSet(_, files) => out.extend(files),
            Self::Libraries(rows) => out.extend(rows.iter().flat_map(Library::files)),
            Self::Linkers(rows) => out.extend(rows.iter().flat_map(Linker::files)),
            _ => {}
        }
    }
}
pub(super) struct SelectedRows<'a>(BTreeMap<&'a str, Option<Vec<Evidence<'a>>>>);
impl<'a> SelectedRows<'a> {
    pub(super) fn files(&self) -> impl Iterator<Item = &File<'a>> {
        let mut out = Vec::new();
        for field in self.0.values().flatten().flatten() {
            field.visit_files(&mut out);
        }
        out.into_iter()
    }
}
fn decode_nodes(value: &Value, depth: usize, remaining: &mut usize) -> bool {
    if depth == 0 || !take(remaining, 1) {
        return false;
    }
    match value {
        Value::Array(items) => items
            .iter()
            .all(|item| decode_nodes(item, depth - 1, remaining)),
        Value::Object(_) => false,
        _ => true,
    }
}
fn read_rows<'a>(
    records: &'a [Value],
    labels: &BTreeSet<&str>,
    merge_order: bool,
    empty_fields: bool,
) -> Result<SelectedRows<'a>, &'static str> {
    let mut nodes = MAX_DECODE_NODES;
    if records.iter().any(|row| !decode_nodes(row, 20, &mut nodes)) {
        return Err("CcInfo decode node limit");
    }
    if records.len() != labels.len() {
        return Err("CcInfo row count");
    }
    let mut rows = BTreeMap::new();
    let mut count = 0usize;
    for row in records {
        let [section, owner, provider, schema, fields] = items(row)? else {
            return Err("CcInfo outer row");
        };
        let owner = text(owner)?;
        let schema = dep_info::flag(schema)?;
        let fields = items(fields)?;
        let expected_section = if empty_fields { EMPTY_FIELD_SECTION } else if merge_order { MERGE_ORDER_SECTION } else { SECTION };
        if empty_fields && !merge_order { return Err("CcInfo empty-field producer scope"); }
        if section != expected_section || !labels.contains(owner)
            || merge_order && (labels.len() != 1 || owner != MERGE_ORDER_OWNER)
        {
            return Err("CcInfo owner");
        }
        let body = if provider.is_null() && !schema && fields.is_empty() {
            None
        } else {
            if provider != PROVIDER || fields.len() != FIELDS.len() {
                return Err("CcInfo provider schema");
            }
            let mut values = Vec::with_capacity(FIELDS.len());
            for ((name, mode), row) in FIELDS.iter().zip(fields) {
                let [actual, field] = items(row)? else {
                    return Err("CcInfo field row");
                };
                if actual != *name {
                    return Err("CcInfo field order");
                }
                let value = evidence(field_mode(name, *mode, empty_fields), field)?;
                if merge_order && *name == "linking_context.linker_inputs.order"
                    && !matches!(&value, Evidence::Open | Evidence::Order(DepsetOrder::Topological))
                {
                    return Err("CcInfo merge-order evidence");
                }
                let mut refs = Vec::new();
                value.visit_files(&mut refs);
                count = count
                    .checked_add(refs.len())
                    .filter(|n| *n <= MAX_MEMBERS)
                    .ok_or("CcInfo File count")?;
                if !schema && !matches!(value, Evidence::Open) {
                    return Err("CcInfo unguarded field");
                }
                values.push(value);
            }
            schema.then_some(values)
        };
        if rows.insert(owner, body).is_some() {
            return Err("CcInfo duplicate owner");
        }
    }
    Ok(SelectedRows(rows))
}

fn exact_provider<'a>(
    value: Option<&'a AnalysisValue>,
    source: &str,
    name: &str,
    schema: &[&str],
) -> Option<&'a ProviderOccurrence> {
    let AnalysisValueKind::Provider(value) = value?.kind() else {
        return None;
    };
    let id = value.identity().user_id()?;
    (id.source_label() == source && id.exported_name() == name && exact_fields(value, schema))
        .then_some(value)
}
fn exact_fields(value: &ProviderOccurrence, schema: &[&str]) -> bool {
    value.has_schema()
        && value.fields().len() == schema.len()
        && value
            .fields()
            .keys()
            .all(|name| schema.contains(&name.as_str()))
}
fn library_provider(value: &AnalysisValue) -> Option<&ProviderOccurrence> {
    let AnalysisValueKind::Provider(value) = value.kind() else {
        return None;
    };
    let id = value.identity().user_id()?;
    let fields = [
        LIB_FILE_FIELDS,
        LIB_LIST_FIELDS,
        LIB_BOOL_FIELDS,
        LIB_PRIVATE_FIELDS,
    ];
    (id.source_label() == LIB_SOURCE
        && id.exported_name() == "LibraryToLinkInfo"
        && value.has_schema()
        && value.fields().len() == fields.iter().map(|f| f.len()).sum::<usize>()
        && value
            .fields()
            .keys()
            .all(|name| fields.iter().any(|f| f.contains(&name.as_str()))))
    .then_some(value)
}
fn merge(left: Verdict, right: Verdict) -> Verdict {
    match (left, right) {
        (Verdict::Different, _) | (_, Verdict::Different) => Verdict::Different,
        (Verdict::Open, _) | (_, Verdict::Open) => Verdict::Open,
        _ => Verdict::Matched,
    }
}
fn take(work: &mut usize, amount: usize) -> bool {
    let Some(left) = work.checked_sub(amount) else {
        return false;
    };
    *work = left;
    true
}
fn one(
    expected: &Option<File<'_>>,
    actual: Option<&AnalysisArtifact>,
    proofs: &FileProofs<'_>,
) -> Verdict {
    match (expected, actual) {
        (Some(file), Some(actual)) => dep_info::compare_artifact(file, actual, proofs),
        (None, None) => Verdict::Matched,
        _ => Verdict::Different,
    }
}
fn compare_files(
    expected: &[File<'_>],
    actual: &[AnalysisValue],
    proofs: &FileProofs<'_>,
    work: &mut usize,
) -> Verdict {
    if expected.len() != actual.len() {
        return Verdict::Different;
    }
    if !take(work, expected.len()) {
        return Verdict::Open;
    }
    expected
        .iter()
        .zip(actual)
        .fold(Verdict::Matched, |v, (f, a)| {
            merge(v, dep_info::compare_file(f, a, proofs))
        })
}
fn compare_artifacts(
    expected: &[File<'_>],
    actual: &[AnalysisArtifact],
    proofs: &FileProofs<'_>,
    work: &mut usize,
) -> Verdict {
    if expected.len() != actual.len() {
        return Verdict::Different;
    }
    if !take(work, expected.len()) {
        return Verdict::Open;
    }
    expected
        .iter()
        .zip(actual)
        .fold(Verdict::Matched, |v, (f, a)| {
            merge(v, dep_info::compare_artifact(f, a, proofs))
        })
}
fn compare_libraries(
    expected: &[Library<'_>],
    actual: &[AnalysisValue],
    proofs: &FileProofs<'_>,
    work: &mut usize,
) -> Verdict {
    if expected.len() != actual.len() {
        return Verdict::Different;
    }
    let mut verdict = Verdict::Matched;
    for (expected, actual) in expected.iter().zip(actual) {
        if !take(work, 20) {
            return merge(verdict, Verdict::Open);
        }
        let Some(actual) = library_provider(actual) else {
            return merge(verdict, Verdict::Open);
        };
        for (field, expected) in LIB_FILE_FIELDS.iter().zip(&expected.singles) {
            let observed = match actual.field(field).map(AnalysisValue::kind) {
                Some(AnalysisValueKind::Artifact(value)) => Some(value),
                Some(AnalysisValueKind::None) => None,
                _ => return Verdict::Different,
            };
            verdict = merge(verdict, one(expected, observed, proofs));
        }
        for (field, expected) in LIB_LIST_FIELDS.iter().zip(&expected.lists) {
            let Some(AnalysisValueKind::List(observed)) =
                actual.field(field).map(AnalysisValue::kind)
            else {
                return Verdict::Different;
            };
            verdict = merge(verdict, compare_files(expected, observed, proofs, work));
        }
        for (field, expected) in LIB_BOOL_FIELDS.iter().zip(&expected.bits) {
            if !matches!(actual.field(field).map(AnalysisValue::kind), Some(AnalysisValueKind::Boolean(v)) if v == *expected)
            {
                return Verdict::Different;
            }
        }
    }
    verdict
}
fn compare_linkers(
    expected: &[Linker<'_>],
    actual: &[AnalysisValue],
    proofs: &FileProofs<'_>,
    work: &mut usize,
) -> Verdict {
    if expected.len() != actual.len() {
        return Verdict::Different;
    }
    let mut verdict = Verdict::Matched;
    for (expected, actual) in expected.iter().zip(actual) {
        if !take(work, 6) {
            return merge(verdict, Verdict::Open);
        }
        let Some(actual) = exact_provider(
            Some(actual),
            LINKER_SOURCE,
            "_LinkerInputInfo",
            LINKER_FIELDS,
        ) else {
            return merge(verdict, Verdict::Open);
        };
        if !matches!(actual.field("owner").map(AnalysisValue::kind), Some(AnalysisValueKind::Label(v))
            if CanonicalLabel::parse(expected.owner).is_ok_and(|owner| &owner == v))
        {
            return Verdict::Different;
        }
        let Some(AnalysisValueKind::List(libraries)) =
            actual.field("libraries").map(AnalysisValue::kind)
        else {
            return Verdict::Different;
        };
        let Some(AnalysisValueKind::List(flags)) =
            actual.field("user_link_flags").map(AnalysisValue::kind)
        else {
            return Verdict::Different;
        };
        let Some(AnalysisValueKind::List(additional)) =
            actual.field("additional_inputs").map(AnalysisValue::kind)
        else {
            return Verdict::Different;
        };
        if flags.len() != expected.flags.len() {
            return Verdict::Different;
        }
        if !take(work, flags.len()) {
            return merge(verdict, Verdict::Open);
        }
        if !flags
            .iter()
            .zip(&expected.flags)
            .all(|(v, e)| matches!(v.kind(), AnalysisValueKind::String(v) if v == *e))
        {
            return Verdict::Different;
        }
        verdict = merge(
            verdict,
            compare_libraries(&expected.libraries, libraries, proofs, work),
        );
        verdict = merge(
            verdict,
            compare_files(&expected.additional, additional, proofs, work),
        );
    }
    verdict
}
fn compare_value(
    expected: &Evidence<'_>,
    actual: &AnalysisValue,
    proofs: &FileProofs<'_>,
    work: &mut usize,
    scratch: &mut usize,
) -> Verdict {
    use Evidence::*;
    if matches!(expected, Open) {
        return Verdict::Open;
    }
    if let Files(files) = expected {
        return match actual.kind() {
            AnalysisValueKind::List(values) => compare_files(files, values, proofs, work),
            _ => Verdict::Different,
        };
    }
    if matches!(expected, NoneValue) {
        return if matches!(actual.kind(), AnalysisValueKind::None) {
            Verdict::Matched
        } else {
            Verdict::Different
        };
    }
    if matches!(expected, EmptyExtras) {
        if !matches!(actual.kind(), AnalysisValueKind::Provider(_)) {
            return Verdict::Different;
        }
        let Some(row) = exact_provider(Some(actual), EXTRA_LIBRARY_SOURCE,
            "ExtraLinkTimeLibrariesInfo", &["libraries"]) else {
            return Verdict::Open;
        };
        return if matches!(row.field("libraries").map(AnalysisValue::kind),
            Some(AnalysisValueKind::List(values)) if values.is_empty()) {
            Verdict::Matched
        } else {
            Verdict::Different
        };
    }
    let AnalysisValueKind::Depset(root) = actual.kind() else {
        return Verdict::Different;
    };
    if let EmptySet(order) = expected {
        return if root.is_empty() && root.order() == *order {
            Verdict::Matched
        } else {
            Verdict::Different
        };
    }
    if let Order(order) = expected {
        return if root.order() == *order {
            Verdict::Matched
        } else {
            Verdict::Different
        };
    }
    if matches!(expected, FileSet(order,_) | Strings(order,_) if root.order() != *order) {
        return Verdict::Different;
    }
    let Ok(values) = root.to_list_charged(|amount, bytes| {
        let visits = work.checked_sub(amount).ok_or(())?;
        let left = scratch.checked_sub(bytes).ok_or(())?;
        *work = visits;
        *scratch = left;
        Ok::<(), ()>(())
    }) else {
        return Verdict::Open;
    };
    match expected {
        FileSet(_, files) => compare_files(files, &values, proofs, work),
        Strings(_, expected) => {
            if values.len() != expected.len() {
                return Verdict::Different;
            }
            if !take(work, values.len()) {
                return Verdict::Open;
            }
            if values
                .iter()
                .zip(expected)
                .all(|(a, b)| matches!(a.kind(),AnalysisValueKind::String(a) if a==*b))
            {
                Verdict::Matched
            } else {
                Verdict::Different
            }
        }
        Linkers(rows) => compare_linkers(rows, &values, proofs, work),
        Libraries(rows) => compare_libraries(rows, &values, proofs, work),
        EmptyLinkstamps(count) => {
            if values.len() != *count {
                return Verdict::Different;
            }
            for value in &values {
                if !take(work, 6) {
                    return Verdict::Open;
                }
                let Some(row) = exact_provider(
                    Some(value),
                    LINKER_SOURCE,
                    "_LinkerInputInfo",
                    LINKER_FIELDS,
                ) else {
                    return Verdict::Open;
                };
                if !matches!(row.field("linkstamps").map(AnalysisValue::kind),Some(AnalysisValueKind::List(list)) if list.is_empty())
                {
                    return Verdict::Different;
                }
            }
            Verdict::Matched
        }
        _ => Verdict::Open,
    }
}
fn header(
    expected: &Evidence<'_>,
    name: &str,
    actual: &AnalysisValue,
    proofs: &FileProofs<'_>,
    work: &mut usize,
) -> Verdict {
    let AnalysisValueKind::CcHeaderInfo(info) = actual.kind() else {
        return Verdict::Open;
    };
    let model = info.model();
    match expected {
        Evidence::One(file) => {
            let actual = match name {
                "header_module" => &model.header_module,
                "pic_header_module" => &model.pic_header_module,
                "separate_module" => &model.separate_module,
                "separate_pic_module" => &model.separate_pic_module,
                _ => return Verdict::Open,
            };
            one(file, actual.as_ref(), proofs)
        }
        Evidence::Files(files) => {
            let actual = match name {
                "modular_public_headers" => &model.modular_public_headers,
                "modular_private_headers" => &model.modular_private_headers,
                "textual_headers" => &model.textual_headers,
                "separate_module_headers" => &model.separate_module_headers,
                _ => return Verdict::Open,
            };
            compare_artifacts(files, actual, proofs, work)
        }
        _ => Verdict::Open,
    }
}
fn compare_field(
    name: &str,
    expected: &Evidence<'_>,
    cc: &ProviderOccurrence,
    dep: Option<&ProviderOccurrence>,
    proofs: &FileProofs<'_>,
    work: &mut usize,
    scratch: &mut usize,
) -> Verdict {
    if matches!(expected, Evidence::Open) || !take(work, 32) {
        return Verdict::Open;
    }
    let Some((group, field)) = name.split_once('.') else {
        return Verdict::Open;
    };
    let actual = match group {
        "compilation_context" => {
            let Some(context) = exact_provider(
                cc.field(group),
                SOURCE,
                "CcCompilationContextInfo",
                COMPILATION_FIELDS,
            ) else {
                return Verdict::Open;
            };
            if let Some(field) = field.strip_prefix("_header_info.") {
                let Some(info) = context.field("_header_info") else {
                    return Verdict::Open;
                };
                return header(expected, field, info, proofs, work);
            }
            context.field(field)
        }
        "_debug_context" => {
            exact_provider(cc.field(group), SOURCE, "CcDebugContextInfo", DEBUG_FIELDS)
                .and_then(|value| value.field(field))
        }
        "linking_context" => exact_provider(
            cc.field(group),
            SOURCE,
            "CcLinkingContextInfo",
            LINKING_FIELDS,
        )
        .and_then(|value| value.field(if field == "_extra_link_time_libraries" {
            field
        } else {
            "linker_inputs"
        })),
        "_legacy_transitive_native_libraries" => cc.field(group),
        "dep_info" => dep.and_then(|value| value.field("transitive_noncrates")),
        _ => None,
    };
    actual.map_or(Verdict::Open, |actual| {
        compare_value(expected, actual, proofs, work, scratch)
    })
}

pub(super) struct CcInfoInputs<'a> {
    configuration: &'a str,
    graph_sha: &'a Value,
    sidecar_sha: &'a Value,
    labels: BTreeSet<&'a str>,
    records: Vec<Value>,
    merge_order: bool,
    empty_fields: bool,
}
pub(super) struct PairedCcInfo<'a> {
    origin: &'a CcInfoInputs<'a>,
    rows: &'a SelectedRows<'a>,
    paired: PairedProviderFiles<'a>,
}
impl<'a> CcInfoInputs<'a> {
    pub(super) fn read(manifest: &'a Value) -> Self {
        assert!(fixture::is_installed_bootstrap(manifest));
        let sidecar = &manifest["cc_info_observable"];
        let empty_fields = sidecar["scope"] == EMPTY_FIELD_SECTION;
        let merge_order = empty_fields || sidecar["scope"] == MERGE_ORDER_SECTION;
        assert_eq!(sidecar["scope"], if empty_fields { EMPTY_FIELD_SECTION } else if merge_order { MERGE_ORDER_SECTION } else { SECTION });
        assert_eq!(sidecar["formatter_sha256"], if empty_fields { EMPTY_FIELD_FORMATTER_SHA256 } else if merge_order { MERGE_ORDER_FORMATTER_SHA256 } else { FORMATTER_SHA256 });
        assert_eq!(
            sidecar["configuration_flags"],
            manifest["configuration_flags"]
        );
        assert_eq!(
            sidecar["bazel_graph_sha256"],
            manifest["bazel_graph_sha256"]
        );
        let graph_path = Path::new(text(&manifest["bazel_graph"]).unwrap());
        let sidecar_path = Path::new(text(&sidecar["path"]).unwrap());
        assert_eq!(graph_path.parent(), sidecar_path.parent());
        assert_eq!(
            sidecar_path.file_name().unwrap(),
            "bazel-cc-info-observable.jsonl"
        );
        let configuration = text(&sidecar["configuration"]).unwrap();
        dep_info::checksum(configuration).unwrap();
        let selected = items(&sidecar["labels"]).unwrap();
        assert!((1..=128).contains(&selected.len()));
        let labels: BTreeSet<_> = selected.iter().map(|label| text(label).unwrap()).collect();
        assert_eq!(selected.len(), labels.len());
        assert!(labels.iter().all(|label| dep_info::label(label)));
        let records = dep_info::records(&fixture::read_pinned(
            sidecar,
            "path",
            "sha256",
            MAX_WIRE as u64,
        ))
        .unwrap();
        Self {
            configuration,
            graph_sha: &manifest["bazel_graph_sha256"],
            sidecar_sha: &sidecar["sha256"],
            labels,
            records,
            merge_order,
            empty_fields,
        }
    }
    pub(super) fn rows(&self) -> SelectedRows<'_> {
        read_rows(&self.records, &self.labels, self.merge_order, self.empty_fields).unwrap()
    }
    pub(super) fn pair<'r>(
        &'r self,
        rows: &'r SelectedRows<'r>,
        aquery: PairedAquery<'_>,
    ) -> Result<PairedCcInfo<'r>, &'static str> {
        let paired = dep_info::pair_provider_files(
            self.configuration,
            &self.labels,
            rows.files().collect(),
            aquery,
        )?;
        Ok(PairedCcInfo {
            origin: self,
            rows,
            paired,
        })
    }
    pub(super) fn report_open(&self, reason: &'static str) {
        println!(
            "SLUG_CQUERY_CC_INFO_REFUSAL {}",
            json!({
                "bazel_capture_sha256":self.sidecar_sha,"bazel_graph_sha256":self.graph_sha,
                "configuration":self.configuration,"selected_rows":self.labels.len(),"reason":reason,
            })
        );
    }
}
impl PairedCcInfo<'_> {
    pub(super) fn compare(self, evaluation: &CqueryCommandEvaluation) -> Result<(), &'static str> {
        let Self {
            origin,
            rows,
            paired,
        } = self;
        let PairedProviderFiles {
            slug_configuration,
            owners,
            proofs,
            mut work,
        } = paired;
        let id = ProviderId::new(SOURCE, "CcInfo").unwrap();
        let dep_id =
            ProviderId::new("@@rules_rust+//rust/private:providers.bzl", "DepInfo").unwrap();
        let mut seen = BTreeSet::new();
        let mut counts = vec![[0usize; 3]; FIELDS.len()];
        let mut scratch = MAX_WIRE;
        for analysis in evaluation.analyses() {
            let Some(key) = analysis.configured_target_key() else {
                continue;
            };
            let Some(&(selected, ref paired)) = owners.get(key.label()) else {
                continue;
            };
            if key != paired {
                continue;
            }
            if !seen.insert(selected) {
                return Err("duplicate_cquery_owner");
            }
            let cc = analysis.providers().user(&id).filter(|p| {
                analysis.kind() == &ConfiguredNodeKind::Rule
                    && analysis.actual_configured_target() == Some(key)
                    && exact_fields(p, CC_FIELDS)
            });
            let dep = analysis.providers().user(&dep_id);
            for (i, (name, _)) in FIELDS.iter().enumerate() {
                let verdict = match (cc, rows.0[selected].as_ref()) {
                    (Some(cc), Some(fields)) => {
                        compare_field(name, &fields[i], cc, dep, &proofs, &mut work, &mut scratch)
                    }
                    _ => Verdict::Open,
                };
                counts[i][verdict as usize] += 1;
            }
        }
        if seen.len() != rows.0.len() {
            return Err("missing_cquery_owner");
        }
        println!(
            "SLUG_CQUERY_CC_INFO_ACTION_PAIRING {}",
            json!({
                "production_edge_profile":"installed_bootstrap","bazel_graph_sha256":origin.graph_sha,
                "edges_equal":true,"source_exec_paths":{"edges_equal":true},
                "configuration_pairs":[[origin.configuration,slug_configuration]],
            })
        );
        println!(
            "SLUG_CQUERY_CC_INFO_OBSERVABLE {}",
            json!({
                "matched":counts.iter().all(|field|field[0]==seen.len()),
                "bazel_capture_sha256":origin.sidecar_sha,"bazel_graph_sha256":origin.graph_sha,
                "configured_rows":seen.len(),"configuration_pair":[origin.configuration,slug_configuration],
                "fields":FIELDS.iter().zip(counts).map(|((name,_),[matched,different,open])|
                    json!([name,matched,different,open])).collect::<Vec<_>>(),
            })
        );
        Ok(())
    }
}

#[test]
fn cc_info_header_and_linker_core_preserve_roles_order_and_unknowns() {
    use slug_build_api_v2::{
        AnalysisArtifact, AnalysisDepset, CcHeaderInfo, CcHeaderInfoInput, ProviderIdentity,
    };
    let a = AnalysisArtifact::Source(CanonicalLabel::parse("@@//:a").unwrap());
    let b = AnalysisArtifact::Source(CanonicalLabel::parse("@@//:b").unwrap());
    let raw = json!([
        "linkers",
        [[
            "@@//:a",
            [[
                [
                    ["@@//:a", "", "a", true, false, false],
                    ["@@//:b", "", "b", true, false, false],
                    null,
                    null,
                    null,
                    null
                ],
                [[], [], [], []],
                [false, false, false, false]
            ]],
            ["-pthread", "-lstdc++"],
            []
        ]]
    ]);
    let expected = evidence(Mode::Linkers, &raw).unwrap();
    let Evidence::Linkers(rows) = &expected else {
        unreachable!()
    };
    let proofs = rows[0]
        .files()
        .map(|f| {
            (
                f,
                Some(if f == rows[0].libraries[0].singles[0].as_ref().unwrap() {
                    a.clone()
                } else {
                    b.clone()
                }),
            )
        })
        .collect();
    let library = |reverse: bool| {
        let mut fields = Vec::new();
        for (index, name) in LIB_FILE_FIELDS.iter().enumerate() {
            let value = match (index, reverse) {
                (0, false) | (1, true) => AnalysisValue::artifact(a.clone()),
                (0, true) | (1, false) => AnalysisValue::artifact(b.clone()),
                _ => AnalysisValue::none(),
            };
            fields.push((*name, value));
        }
        for name in LIB_LIST_FIELDS {
            fields.push((*name, AnalysisValue::list(Vec::new())));
        }
        for name in LIB_BOOL_FIELDS {
            fields.push((*name, AnalysisValue::boolean(false)));
        }
        for name in LIB_PRIVATE_FIELDS {
            fields.push((*name, AnalysisValue::none()));
        }
        AnalysisValue::provider(
            ProviderOccurrence::new(
                ProviderIdentity::user(ProviderId::new(LIB_SOURCE, "LibraryToLinkInfo").unwrap()),
                fields,
            )
            .with_schema_classification(true),
        )
    };
    let actual = |reverse: bool, flags: Vec<AnalysisValue>| {
        let linker = ProviderOccurrence::new(
            ProviderIdentity::user(ProviderId::new(LINKER_SOURCE, "_LinkerInputInfo").unwrap()),
            [
                (
                    "owner",
                    AnalysisValue::label(CanonicalLabel::parse("@@//:a").unwrap()),
                ),
                ("libraries", AnalysisValue::list(vec![library(reverse)])),
                ("user_link_flags", AnalysisValue::list(flags)),
                ("additional_inputs", AnalysisValue::list(Vec::new())),
                ("linkstamps", AnalysisValue::list(Vec::new())),
            ],
        )
        .with_schema_classification(true);
        AnalysisValue::depset(
            AnalysisDepset::new(
                DepsetOrder::Topological,
                vec![AnalysisValue::provider(linker)],
                vec![],
            )
            .unwrap(),
        )
    };
    let flags = || {
        vec![
            AnalysisValue::string("-pthread"),
            AnalysisValue::string("-lstdc++"),
        ]
    };
    let compare =
        |actual: &AnalysisValue| compare_value(&expected, actual, &proofs, &mut 4096, &mut 65536);
    assert_eq!(compare(&actual(false, flags())), Verdict::Matched);
    assert_eq!(compare(&actual(true, flags())), Verdict::Different);
    let mut swapped = flags();
    swapped.reverse();
    assert_eq!(compare(&actual(false, swapped)), Verdict::Different);
    assert_eq!(
        compare_value(
            &Evidence::Open,
            &actual(false, flags()),
            &proofs,
            &mut 4096,
            &mut 65536
        ),
        Verdict::Open
    );
    assert_eq!(
        compare_linkers(rows, &[], &proofs, &mut 4096),
        Verdict::Different
    );
    assert!(!safe_flag("-Lother"));

    let header_body = json!(["files", [["@@//:a", "", "a", true, false, false]]]);
    let headers = evidence(Mode::Files, &header_body).unwrap();
    let Evidence::Files(header_files) = &headers else {
        unreachable!()
    };
    let header_proofs = BTreeMap::from([(&header_files[0], Some(a.clone()))]);
    let native = |artifact: AnalysisArtifact| {
        AnalysisValue::cc_header_info(
            CcHeaderInfo::create(
                CcHeaderInfoInput {
                    modular_public_headers: vec![artifact].into_boxed_slice(),
                    ..Default::default()
                },
                false,
                &[],
            )
            .unwrap(),
        )
    };
    assert_eq!(
        header(
            &headers,
            "modular_public_headers",
            &native(a),
            &header_proofs,
            &mut 4096
        ),
        Verdict::Matched
    );
    assert_eq!(
        header(
            &headers,
            "modular_public_headers",
            &native(b),
            &header_proofs,
            &mut 4096
        ),
        Verdict::Different
    );
    assert_eq!(
        evidence(Mode::Open, &json!(["one", null])).err(),
        Some("CcInfo field evidence")
    );
}


#[test]
fn cc_info_empty_fields_preserve_order_none_and_extra_provider_identity() {
    use slug_build_api_v2::{AnalysisDepset, ProviderIdentity};
    let proofs = BTreeMap::new();
    let compare = |expected: &Evidence<'_>, actual: &AnalysisValue|
        compare_value(expected, actual, &proofs, &mut 128, &mut 4096);
    let empty = json!(["empty_set", "postorder"]);
    for name in ["compilation_context.includes", "compilation_context._virtual_to_original_headers",
        "compilation_context._direct_module_maps", "dep_info.transitive_noncrates.private_library_payload"] {
        let expected = evidence(field_mode(name, Mode::Open, true), &empty).unwrap();
        assert!(evidence(field_mode(name, Mode::Open, false), &empty).is_err());
        assert_eq!(compare(&expected, &AnalysisValue::depset(AnalysisDepset::empty(DepsetOrder::Postorder))), Verdict::Matched);
        assert_eq!(compare(&expected, &AnalysisValue::depset(AnalysisDepset::empty(DepsetOrder::Preorder))), Verdict::Different);
        let nonempty = AnalysisValue::depset(AnalysisDepset::new(DepsetOrder::Postorder,
            vec![AnalysisValue::string("path")], Vec::new()).unwrap());
        assert_eq!(compare(&expected, &nonempty), Verdict::Different);
    }
    assert!(evidence(field_mode("compilation_context._header_info.deps", Mode::Open, true), &empty).is_err());
    let none = json!(["none"]);
    let expected = evidence(Mode::NoneOnly, &none).unwrap();
    assert_eq!(compare(&expected, &AnalysisValue::none()), Verdict::Matched);
    let list = AnalysisValue::list(Vec::<AnalysisValue>::new());
    assert_eq!(compare(&expected, &list), Verdict::Different);
    let extras = json!(["empty_extras"]);
    let expected = evidence(Mode::EmptyExtras, &extras).unwrap();
    let extra = |source, rows| AnalysisValue::provider(ProviderOccurrence::new(
        ProviderIdentity::user(ProviderId::new(source, "ExtraLinkTimeLibrariesInfo").unwrap()),
        [("libraries", AnalysisValue::list(rows))],
    ).with_schema_classification(true));
    assert_eq!(compare(&expected, &extra(EXTRA_LIBRARY_SOURCE, Vec::new())), Verdict::Matched);
    assert_eq!(compare(&expected, &extra("@@//:foreign.bzl", Vec::new())), Verdict::Open);
    assert_eq!(compare(&expected, &extra(EXTRA_LIBRARY_SOURCE, vec![AnalysisValue::none()])), Verdict::Different);
    assert_eq!(compare(&expected, &AnalysisValue::none()), Verdict::Different);
}
