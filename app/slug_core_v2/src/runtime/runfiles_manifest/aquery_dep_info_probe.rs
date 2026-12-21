//! Paired observable DepInfo fields from the ordinary installed commands.

#[path = "aquery_dep_info_sources.rs"]
mod crate_sources;

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::path::Path;

use serde_json::Value;
use serde_json::json;
use slug_analysis_v2::ConfiguredNodeKind;
use slug_analysis_v2::ConfiguredTargetKey;
use slug_build_api_v2::ActionOutputKind;
use slug_build_api_v2::AnalysisArtifact;
use slug_build_api_v2::AnalysisValue;
use slug_build_api_v2::AnalysisValueKind;
use slug_build_api_v2::AnalysisValueType;
use slug_build_api_v2::DepsetOrder;
use slug_build_api_v2::ProviderId;
use slug_build_api_v2::ProviderOccurrence;
use slug_identity_v2::CanonicalLabel;

use crate::runtime::CqueryCommandError;

use super::BuildCommandEvaluation;
use super::bazel;
use super::edges;
use super::fixture;
use super::inventory::OutputPath;
use super::slug_edges;

const PROVIDER_SOURCE: &str = "@@rules_rust+//rust/private:providers.bzl";
const PROVIDER: &str = "@@rules_rust+//rust/private:providers.bzl%DepInfo";
const SECTION: &str = "slug-dep-info-observable-v1";
const BUILD_INFO_SECTION: &str = "slug-dep-info-observable-build-infos-v2";
const DIRECT_VARIANT_SECTION: &str = "slug-dep-info-observable-crate-closure-v5";
const DIRECT_VARIANT_OWNER: &str = "@@//app/slug_reapi_cache_v2:slug_reapi_cache_v2";
const DIRECT_VARIANT_FORMATTER_SHA256: &str = "671de4d009800e092102e2136604bac41f676f3baf4f907cc40fe56ff9a558c3";
const DIRECT_VARIANT_FIELDS: &[&str] = &["build_info", "cc_info", "crate_group_info", "crate_info", "dep_info"];
const BUILD_INFO_FORMATTER_SHA256: &str = "0614149f4cd3273bc05599643c9e0b21147c4b327f025eded9d7104400ab40e0";
const BUILD_INFO_FIELDS: [&str; 7] = [
    "compile_data", "dep_env", "flags", "link_search_paths", "linker_flags", "out_dir", "rustc_env",
];
const MAX_BUILD_INFO_ROWS: usize = 128;
const MAX_WIRE: usize = 1 << 20;
const FORMATTER_SHA256: &str = "df10f1034b6108a2d4d7f5c67a4630edaeddcc50a5bb07bbfa9abea9d39ef5aa";
const MAX_LABELS: usize = 128;
const MAX_MEMBERS: usize = 4096;
const MAX_COORDINATE: usize = 4096;
const FIELDS: [&str; 10] = [
    "dep_env",
    "direct_crates",
    "link_search_path_files",
    "transitive_build_infos",
    "transitive_crate_outputs",
    "transitive_crates",
    "transitive_data",
    "transitive_metadata_outputs",
    "transitive_noncrates",
    "transitive_proc_macro_data",
];

fn nested(field: usize) -> bool {
    matches!(field, 1 | 3 | 5 | 8)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Verdict {
    Matched = 0,
    Different = 1,
    Open = 2,
}

#[derive(Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct File<'a> {
    owner: &'a str,
    root: &'a str,
    path: &'a str,
    source: bool,
    directory: bool,
    symlink: bool,
}

impl File<'_> {
    /// The exact raw coordinate must be a regular main-repository Source
    /// File in the selected package. Its actual counterpart is still checked
    /// by compare_file before a consumer may use this directory role.
    pub(super) fn is_main_source_in_package(&self, package: &str) -> bool {
        self.source && self.root.is_empty() && !self.directory && !self.symlink
            && self.owner.strip_prefix("@@//").and_then(|label| label.split_once(':'))
                .is_some_and(|(owner, _)| owner == package)
            && (package.is_empty() || self.path.strip_prefix(package)
                .is_some_and(|suffix| suffix.starts_with('/')))
    }
}

fn relative(path: &str, empty: bool) -> bool {
    path.len() <= MAX_COORDINATE
        && ((empty && path.is_empty())
            || path.split('/').all(|part| {
                !matches!(part, "" | "." | "..")
                    && part
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || b"_+-.".contains(&byte))
            }))
}

pub(super) fn label(value: &str) -> bool {
    value.len() <= MAX_COORDINATE
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_+-.@/:".contains(&byte))
        && CanonicalLabel::parse(value).is_ok_and(|label| label.to_string() == value)
}

pub(super) fn items(value: &Value) -> Result<&[Value], &'static str> {
    value.as_array().map(Vec::as_slice).ok_or("DepInfo array")
}

pub(super) fn text(value: &Value) -> Result<&str, &'static str> {
    value.as_str().ok_or("DepInfo string")
}

pub(super) fn flag(value: &Value) -> Result<bool, &'static str> {
    value.as_bool().ok_or("DepInfo boolean")
}

pub(super) fn file(value: &Value) -> Result<File<'_>, &'static str> {
    let [owner, root, path, source, directory, symlink] = items(value)? else {
        return Err("DepInfo File row width");
    };
    let (owner, root, path) = (text(owner)?, text(root)?, text(path)?);
    let (source, directory, symlink) = (flag(source)?, flag(directory)?, flag(symlink)?);
    if !label(owner)
        || !relative(root, source)
        || !relative(path, false)
        || (!root.is_empty()
            && !path
                .strip_prefix(root)
                .is_some_and(|suffix| suffix.starts_with('/')))
    {
        return Err("DepInfo invalid File coordinate");
    }
    Ok(File {
        owner,
        root,
        path,
        source,
        directory,
        symlink,
    })
}

pub(super) fn order(value: &Value) -> Result<DepsetOrder, &'static str> {
    match text(value)? {
        "default" => Ok(DepsetOrder::Default),
        "postorder" => Ok(DepsetOrder::Postorder),
        "preorder" => Ok(DepsetOrder::Preorder),
        "topological" => Ok(DepsetOrder::Topological),
        _ => Err("DepInfo invalid order"),
    }
}

enum Field<'a> {
    Open,
    None,
    File(File<'a>),
    Depset(DepsetOrder, Vec<File<'a>>),
    BuildInfos(DepsetOrder, Vec<BuildInfoRow<'a>>),
    DirectAliases(Vec<DirectAliasRow<'a>>),
    CrateMembers(Vec<CrateMember<'a>>),
}

// Each member borrows its File coordinate by position from transitive_crate_outputs.
struct CrateMember<'a> {
    name: &'a str,
    kind: &'a str,
}

struct DirectAliasRow<'a> {
    name: &'a str,
    owner: &'a str,
    output: File<'a>,
    metadata: Option<File<'a>>,
    pipelining: bool,
}

#[derive(Default)]
struct DirectAliasStats {
    members: usize,
    body: [usize; 3],
    nominal: [usize; 2],
    consumer: bool,
}

struct BuildInfoRow<'a> {
    bazel_nominal: bool,
    fields: [Field<'a>; 7],
}

#[derive(Default)]
struct BuildInfoStats {
    members: usize,
    body: [usize; 3],
    nominal: [usize; 2],
    complete: usize,
}

fn count(value: &Value) -> Result<u64, &'static str> {
    value.as_u64().ok_or("DepInfo invalid refusal count")
}

fn field(index: usize, value: &Value) -> Result<Field<'_>, &'static str> {
    match items(value)? {
        [tag] if tag == "none" && index == 0 => Ok(Field::None),
        [tag, value] if tag == "file" && index == 0 => Ok(Field::File(file(value)?)),
        [tag, mode, values] if tag == "depset" && index != 0 => {
            let values = items(values)?;
            if values.len() > MAX_MEMBERS || (nested(index) && !values.is_empty()) {
                return Err("DepInfo invalid depset evidence");
            }
            Ok(Field::Depset(
                order(mode)?,
                values.iter().map(file).collect::<Result<_, _>>()?,
            ))
        }
        [tag, reason, members, first] if tag == "open" => {
            let reason = text(reason)?;
            let valid = match reason {
                "nested_identity_unavailable" if nested(index) => {
                    (1..=MAX_MEMBERS as u64).contains(&count(members)?) && count(first)? == 0
                }
                "unsupported_file" if index != 0 && !nested(index) => {
                    let members = count(members)?;
                    (1..=MAX_MEMBERS as u64).contains(&members) && count(first)? < members
                }
                "unsupported_file" if index == 0 => members.is_null() && first.is_null(),
                "field_absent" | "wire_limit" => members.is_null() && first.is_null(),
                "expected_depset" | "member_limit" | "depset_order_unavailable" if index != 0 => {
                    members.is_null() && first.is_null()
                }
                _ => false,
            };
            valid
                .then_some(Field::Open)
                .ok_or("DepInfo invalid refusal")
        }
        _ => Err("DepInfo invalid field evidence"),
    }
}

type Rows<'a> = BTreeMap<&'a str, Option<Vec<Field<'a>>>>;

fn field_with_build_infos(index: usize, value: &Value, enabled: bool) -> Result<Field<'_>, &'static str> {
    if enabled && index == 3
        && let [tag, mode, members] = items(value)?
        && tag == "build_infos"
    {
        if order(mode)? != DepsetOrder::Default {
            return Err("BuildInfo member order");
        }
        let members = items(members)?;
        if !(1..=MAX_BUILD_INFO_ROWS).contains(&members.len()) {
            return Err("BuildInfo member count");
        }
        let rows = members.iter().map(|row| {
            let [nominal, fields] = items(row)? else {
                return Err("BuildInfo member width");
            };
            let fields = items(fields)?;
            if fields.len() != BUILD_INFO_FIELDS.len() {
                return Err("BuildInfo fields width");
            }
            let fields = fields.iter().enumerate()
                .map(|(index, value)| field(if index == 0 { 2 } else { 0 }, value))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(BuildInfoRow {
                bazel_nominal: flag(nominal)?,
                fields: fields.try_into().map_err(|_| "BuildInfo fields width")?,
            })
        }).collect::<Result<Vec<_>, &'static str>>()?;
        return Ok(Field::BuildInfos(DepsetOrder::Default, rows));
    }
    field(index, value)
}

fn field_with_direct_variants(index: usize, value: &Value, build_infos: bool, direct_variants: bool) -> Result<Field<'_>, &'static str> {
    if direct_variants && index == 5
        && let [tag, mode, members] = items(value)?
        && tag == "crate_members"
    {
        let members = items(members)?;
        if mode != "default" || !(1..=MAX_BUILD_INFO_ROWS).contains(&members.len()) {
            return Err("DepInfo crate member order or count");
        }
        let rows = members.iter().map(|row| {
            let [name, kind] = items(row)? else { return Err("DepInfo crate member width"); };
            let (name, kind) = (text(name)?, text(kind)?);
            if !(1..=MAX_COORDINATE).contains(&name.len())
                || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                || !matches!(kind, "rlib" | "proc-macro")
            {
                return Err("DepInfo crate member name or kind");
            }
            Ok(CrateMember { name, kind })
        }).collect::<Result<_, _>>()?;
        return Ok(Field::CrateMembers(rows));
    }
    if direct_variants && index == 1
        && let [tag, mode, members] = items(value)?
        && tag == "direct_aliases"
    {
        if mode != "default" { return Err("DepInfo direct alias order"); }
        let members = items(members)?;
        if members.is_empty() || members.len() > MAX_BUILD_INFO_ROWS { return Err("DepInfo direct alias count"); }
        let rows = members.iter().map(|row| {
            let [name, owner, output, metadata, pipelining] = items(row)? else { return Err("DepInfo direct alias row"); };
            let (name, owner) = (text(name)?, text(owner)?);
            if name.is_empty() || name.len() > MAX_COORDINATE
                || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b"_+.-".contains(&b)) || !label(owner)
            { return Err("DepInfo direct alias fields"); }
            let output = file(output)?;
            let metadata = if metadata.is_null() { None } else { Some(file(metadata)?) };
            if std::iter::once(&output).chain(metadata.iter()).any(|file|
                file.source || file.directory || file.symlink || file.owner != owner)
            { return Err("DepInfo direct alias generated File role"); }
            Ok(DirectAliasRow { name, owner, output, metadata, pipelining: flag(pipelining)? })
        }).collect::<Result<_, _>>()?;
        return Ok(Field::DirectAliases(rows));
    }
    field_with_build_infos(index, value, build_infos)
}

fn read_rows<'a>(records: &'a [Value], labels: &BTreeSet<&str>, build_infos: bool, direct_variants: bool) -> Result<Rows<'a>, &'static str> {
    if records.len() != labels.len() {
        return Err("DepInfo selected row count differs");
    }
    let mut rows = BTreeMap::new();
    let mut file_rows = 0usize;
    let mut build_rows = 0usize;
    for record in records {
        let [section, selected, provider, schema, fields] = items(record)? else {
            return Err("DepInfo invalid outer row");
        };
        let selected = text(selected)?;
        let schema = flag(schema)?;
        let fields = items(fields)?;
        let expected_section = if direct_variants { DIRECT_VARIANT_SECTION } else if build_infos { BUILD_INFO_SECTION } else { SECTION };
        if section != expected_section || !labels.contains(selected)
            || direct_variants && (!build_infos || selected != DIRECT_VARIANT_OWNER || labels.len() != 1) {
            return Err("DepInfo unexpected selected label");
        }
        let fields = if provider.is_null() && !schema && fields.is_empty() {
            None
        } else {
            if provider != PROVIDER || fields.len() != FIELDS.len() {
                return Err("DepInfo wrong provider or schema");
            }
            let mut parsed = Vec::with_capacity(FIELDS.len());
            for (index, (field_name, row)) in FIELDS.iter().zip(fields).enumerate() {
                let [name, value] = items(row)? else {
                    return Err("DepInfo invalid field width");
                };
                if name != *field_name
                    || (schema && value.get(1).is_some_and(|v| v == "field_absent"))
                {
                    return Err("DepInfo field order or schema differs");
                }
                let evidence = field_with_direct_variants(index, value, build_infos, direct_variants)?;
                file_rows += all_files(&evidence).count();
                if let Field::BuildInfos(_, rows) = &evidence {
                    build_rows += rows.len();
                }
                if file_rows > MAX_MEMBERS || build_rows > MAX_MEMBERS {
                    return Err("DepInfo selected File coordinate limit");
                }
                parsed.push(evidence);
            }
            if let Field::CrateMembers(members) = &parsed[5] {
                let Field::Depset(DepsetOrder::Default, outputs) = &parsed[4] else {
                    return Err("DepInfo crate members require default outputs");
                };
                let mut paths = BTreeSet::new();
                if outputs.len() != members.len() || outputs.iter().any(|file| {
                    file.source || file.directory || file.symlink || !paths.insert(file.path)
                }) {
                    return Err("DepInfo crate members require distinct generated outputs");
                }
            }
            schema.then_some(parsed)
        };
        if rows.insert(selected, fields).is_some() {
            return Err("DepInfo duplicate selected row");
        }
    }
    Ok(rows)
}

fn files<'a, 'b>(field: &'a Field<'b>) -> &'a [File<'b>] {
    match field {
        Field::File(file) => std::slice::from_ref(file),
        Field::Depset(_, files) => files,
        Field::Open | Field::None | Field::BuildInfos(..) | Field::DirectAliases(..)
        | Field::CrateMembers(..) => &[],
    }
}

fn all_files<'a, 'b>(field: &'a Field<'b>) -> impl Iterator<Item = &'a File<'b>> {
    let rows = match field {
        Field::BuildInfos(_, rows) => rows.as_slice(),
        _ => &[],
    };
    let aliases = match field {
        Field::DirectAliases(rows) => rows.as_slice(),
        _ => &[],
    };
    files(field).iter().chain(rows.iter().flat_map(|row| row.fields.iter().flat_map(files)))
        .chain(aliases.iter().flat_map(|row| std::iter::once(&row.output).chain(row.metadata.iter())))
}

#[derive(Clone, Copy)]
struct Declaration {
    action: usize,
    slot: usize,
    directory: bool,
}

enum FileSlot {
    Missing,
    Unique(Declaration),
    Ambiguous,
}

/// Receives exact generated coordinates from the original Bazel output-ID pass.
pub(super) struct BazelFiles<'a> {
    paths: BTreeMap<&'a str, FileSlot>,
    bin_names: BTreeSet<&'a str>,
    path_bytes_left: usize,
    path_limit: bool,
}

impl<'a> BazelFiles<'a> {
    fn from_rows(rows: &Rows<'a>) -> Self {
        Self::from_files(rows.values().flatten().flatten().flat_map(all_files))
    }

    pub(super) fn from_files<'f>(files: impl IntoIterator<Item = &'f File<'a>>) -> Self
    where
        'a: 'f,
    {
        let mut paths = BTreeMap::new();
        let mut bin_names = BTreeSet::new();
        for file in files.into_iter().filter(|file| !file.source) {
            paths.insert(file.path, FileSlot::Missing);
            if let Some(name) = file.path.strip_prefix(file.root).and_then(|path| path.strip_prefix('/')) {
                bin_names.insert(name);
            }
        }
        Self {
            paths,
            bin_names,
            path_bytes_left: MAX_WIRE,
        path_limit: false,
        }
    }

    pub(super) fn from_bounded_files<'f>(
        files: impl IntoIterator<Item = &'f File<'a>>,
    ) -> Result<Self, &'static str>
    where
        'a: 'f,
    {
        let mut selected = BTreeSet::new();
        for file in files {
            if selected.len() == MAX_MEMBERS && !selected.contains(file) {
                return Err("combined_provider_file_limit");
            }
            selected.insert(file);
        }
        Ok(Self::from_files(selected))
    }

    pub(super) fn requests(&self, output: &OutputPath) -> bool {
        !self.path_limit
            && matches!(output, OutputPath::Bin(path) if self.bin_names.contains(path.as_str()))
    }

    pub(super) fn record_components(
        &mut self,
        parts: &[&str],
        action: usize,
        slot: usize,
        directory: bool,
    ) {
        let bytes =
            parts.iter().map(|part| part.len()).sum::<usize>() + parts.len().saturating_sub(1);
        let Some(left) = self.path_bytes_left.checked_sub(bytes) else {
            self.path_limit = true;
            return;
        };
        self.path_bytes_left = left;
        self.record(&parts.join("/"), action, slot, directory);
    }

    fn record(&mut self, path: &str, action: usize, slot: usize, directory: bool) {
        let Some(entry) = self.paths.get_mut(path) else {
            return;
        };
        *entry = match entry {
            FileSlot::Missing => FileSlot::Unique(Declaration {
                action,
                slot,
                directory,
            }),
            FileSlot::Unique(_) | FileSlot::Ambiguous => FileSlot::Ambiguous,
        };
    }
}

/// This temporary view never outlives the already accepted Aquery.
struct FileJoins<'a> {
    bazel: &'a edges::EdgeGraph,
    slug: &'a edges::EdgeGraph,
    counterparts: &'a [usize],
    outputs: &'a BazelFiles<'a>,
    actions: &'a [&'a slug_analysis_v2::ConfiguredAction],
    sources: BTreeMap<&'a str, u8>,
}

impl FileJoins<'_> {
    fn prove(&self, expected: &File<'_>, work: &mut usize) -> Option<AnalysisArtifact> {
        if expected.source {
            // Confirm that both exact graph inventories saw this source path.
            // Only the empty source-root spelling is admitted.
            if !expected.root.is_empty()
                || expected.directory
                || expected.symlink
                || self.sources.get(expected.path) != Some(&3)
            {
                return None;
            }
            let source = AnalysisArtifact::Source(CanonicalLabel::parse(expected.owner).ok()?);
            return (source.path().as_ref() == expected.path).then_some(source);
        }
        let FileSlot::Unique(declared) = self.outputs.paths.get(expected.path)? else {
            return None;
        };
        let slug_action = *self.counterparts.get(declared.action)?;
        let bazel_action = self.bazel.actions.get(declared.action)?;
        let slug_row = self.slug.actions.get(slug_action)?;
        let action = self.actions.get(slug_action)?;
        let (Some(OutputPath::Bin(left)), Some(OutputPath::Bin(right))) = (
            bazel_action.outputs.get(declared.slot),
            slug_row.outputs.get(declared.slot),
        ) else {
            return None;
        };
        if expected
                .path
                .strip_prefix(expected.root)
                .and_then(|p| p.strip_prefix('/'))
                != Some(left.as_str())
            || !expected.root.starts_with("bazel-out/")
            || !expected.root.ends_with("/bin")
            || expected.root.matches('/').count() != 2
            || bazel_action.owner != expected.owner
            || declared.directory != expected.directory
        {
            return None;
        }
        *work = work.checked_sub(action.outputs().len())?;
        let mut declarations = action
            .outputs()
            .iter()
            .filter(|o| o.root_relative_path() == right);
        let output = declarations.next()?;
        if declarations.next().is_some()
            || expected.directory != (output.kind() == ActionOutputKind::Directory)
            || expected.symlink != (output.kind() == ActionOutputKind::Symlink)
            || output.kind() == ActionOutputKind::RunfilesTree
        {
            return None;
        }
        if left != right {
            self.prove_portable_solib(bazel_action, slug_row, action, output, work)?;
        }
        Some(AnalysisArtifact::Derived {
            owner: action.context().owner().artifact_owner(),
            output: output.clone(),
        })
    }

    /// Reuse the accepted graph's explicit portable Solib pairing only for
    /// its actual one-input, one-output declaration. The returned File is the
    /// native Solib output; its target is independently bound below.
    fn prove_portable_solib(
        &self,
        left: &edges::EdgeAction,
        right: &edges::EdgeAction,
        action: &slug_analysis_v2::ConfiguredAction,
        output: &slug_build_api_v2::ActionOutput,
        work: &mut usize,
    ) -> Option<()> {
        if left.family != "SolibSymlink"
            || right.family != "SolibSymlink"
            || left.owner != right.owner
            || left.role != right.role
            || left.config_id == 0
            || right.config_id == 0
            || left.solib_portable_output.as_ref()? != right.solib_portable_output.as_ref()?
            || left.outputs.len() != 1
            || right.outputs.len() != 1
            || left.repeated != 0
            || right.repeated != 0
            || !left.source_inputs.is_empty()
            || !right.source_inputs.is_empty()
            || output.kind() != ActionOutputKind::File
        {
            return None;
        }
        let [only] = action.outputs() else { return None };
        let spec = action.solib_symlink_spec()?;
        if only != output || spec.output() != output {
            return None;
        }
        let [left_input] = left.inputs.as_deref()? else { return None };
        let [right_input] = right.inputs.as_deref()? else { return None };
        let edges::InputRef::Produced { action: left_producer, output: left_slot } = left_input.unpack() else { return None };
        let edges::InputRef::Produced { action: right_producer, output: right_slot } = right_input.unpack() else { return None };
        if self.counterparts.get(left_producer).copied() != Some(right_producer)
            || left_slot != right_slot
        {
            return None;
        }
        let (Some(OutputPath::Bin(left_path)), Some(OutputPath::Bin(right_path))) = (
            self.bazel.actions.get(left_producer)?.outputs.get(left_slot),
            self.slug.actions.get(right_producer)?.outputs.get(right_slot),
        ) else { return None };
        let AnalysisArtifact::Derived { owner, output: target } = spec.input() else { return None };
        let producer = self.actions.get(right_producer)?;
        if left_path != right_path
            || target.root_relative_path() != right_path
            || target.kind() != ActionOutputKind::File
            || owner != &producer.context().owner().artifact_owner()
        {
            return None;
        }
        // The underlying target's exact native declaration must still be
        // present and unique in its own paired producer's output roster.
        *work = work.checked_sub(producer.outputs().len())?;
        let mut matches = producer.outputs().iter().filter(|candidate| candidate.root_relative_path() == right_path);
        if matches.next()? != target || matches.next().is_some() {
            return None;
        }
        Some(())
    }
}

pub(super) type FileProofs<'a> = BTreeMap<&'a File<'a>, Option<AnalysisArtifact>>;

pub(super) fn compare_file(expected: &File<'_>, observed: &AnalysisValue, proofs: &FileProofs<'_>) -> Verdict {
    let AnalysisValueKind::Artifact(observed) = observed.kind() else {
        return Verdict::Different;
    };
    compare_artifact(expected, observed, proofs)
}

pub(super) fn compare_artifact(expected: &File<'_>, observed: &AnalysisArtifact, proofs: &FileProofs<'_>) -> Verdict {
    if matches!(observed, AnalysisArtifact::WorkspaceStatus(_)) {
        return Verdict::Open;
    }
    match proofs.get(expected) {
        Some(Some(proved)) if proved == observed => Verdict::Matched,
        Some(Some(_)) => Verdict::Different,
        _ => Verdict::Open,
    }
}

fn compare_field(
    evidence: &Field<'_>,
    observed: &AnalysisValue,
    proofs: &FileProofs<'_>,
    work: &mut usize,
    scratch: &mut usize,
    index: usize,
    reserve_files: bool,
) -> Verdict {
    match (evidence, observed.kind()) {
        // The compact rows omit nested provider bodies. Compare their
        // projection separately after all ordinary fields have had a turn.
        (Field::Open | Field::CrateMembers(_), _) => Verdict::Open,
        (Field::None, AnalysisValueKind::None) => Verdict::Matched,
        (Field::File(expected), _) => compare_file(expected, observed, proofs),
        (Field::Depset(order, expected), AnalysisValueKind::Depset(root)) => {
            if root.order() != *order || root.is_empty() != expected.is_empty() {
                return Verdict::Different;
            }
            if root.is_empty() {
                return Verdict::Matched;
            }
            if nested(index) || root.element_type() != AnalysisValueType::Artifact {
                return Verdict::Open;
            }
            // The configured v5 capture bounds the total File count. Avoid
            // repeated output and collision-link growth before checking crates.
            // An underestimated count still walks every distinct member.
            let hint = if reserve_files { expected.len() } else { 0 };
            let Ok(actual) = root.to_list_charged_with_capacity(hint, |more_work, more_bytes| {
                let remaining = work.checked_sub(more_work).ok_or(())?;
                let bytes = scratch.checked_sub(more_bytes).ok_or(())?;
                *work = remaining;
                *scratch = bytes;
                Ok::<(), ()>(())
            }) else {
                return Verdict::Open;
            };
            if expected.len() != actual.len() {
                return Verdict::Different;
            }
            let mut verdict = Verdict::Matched;
            for (expected, actual) in expected.iter().zip(&actual) {
                match compare_file(expected, actual, proofs) {
                    Verdict::Matched => {}
                    Verdict::Different => return Verdict::Different,
                    Verdict::Open => verdict = Verdict::Open,
                }
            }
            verdict
        }
        _ => Verdict::Different,
    }
}

pub(super) fn checksum(value: &str) -> Result<[u8; 32], &'static str> {
    let mut decoded = [0; 32];
    if value.bytes().any(|byte| byte.is_ascii_uppercase()) {
        return Err("DepInfo uppercase configuration checksum");
    }
    hex::decode_to_slice(value, &mut decoded)
        .map_err(|_| "DepInfo invalid configuration checksum")?;
    Ok(decoded)
}

pub(super) fn records(bytes: &[u8]) -> Result<Vec<Value>, &'static str> {
    let body = bytes
        .strip_suffix(b"\n")
        .ok_or("DepInfo missing final LF")?;
    if !body.is_ascii() || body.is_empty() || bytes.len() > MAX_WIRE {
        return Err("DepInfo invalid capture envelope");
    }
    let lines = body.split(|&byte| byte == b'\n');
    lines
        .take(MAX_LABELS + 1)
        .map(|line| serde_json::from_slice(line).map_err(|_| "DepInfo invalid JSON row"))
        .collect()
}

// The existing contributor witness has already bound each raw Bazel
// producer/input coordinate to its rendered Slug counterpart. Match its
// ordered alias-only commitment using the same ordinary File catalog.
fn direct_alias_roles(
    rows: &[DirectAliasRow<'_>],
    files: &BazelFiles<'_>,
    proof: &Value,
) -> Option<[u8; 32]> {
    use super::edges::InputRef;
    use super::edges::PackedInputRef;
    let roles = &proof["direct_alias_roles"];
    if proof["matched"] != true || roles["members"].as_u64()? != rows.len() as u64 {
        return None;
    }
    let branch = roles["branch"].as_str()?;
    let mut writer = super::rustc_wrapper_pair::DirectAliasRoles::new(branch).ok()?;
    let coordinate = |file: &File<'_>| -> Option<PackedInputRef> {
        let FileSlot::Unique(declaration) = files.paths.get(file.path)? else {
            return None;
        };
        if declaration.directory {
            return None;
        }
        InputRef::Produced {
            action: declaration.action,
            output: declaration.slot,
        }
        .pack()
        .ok()
    };
    for row in rows {
        let object = coordinate(&row.output)?;
        let (input, role) = if branch == "metadata"
            && row.pipelining
            && let Some(metadata) = &row.metadata
        {
            let input = coordinate(metadata)?;
            let (
                InputRef::Produced {
                    action: object_action,
                    ..
                },
                InputRef::Produced {
                    action: input_action,
                    ..
                },
            ) = (object.unpack(), input.unpack())
            else {
                return None;
            };
            (input, if object_action == input_action { 1 } else { 2 })
        } else {
            (object, 0)
        };
        writer.record(row.name, role, object, input).ok()?;
    }
    let observed = writer.finish();
    if observed != *roles {
        return None;
    }
    checksum(observed["sha256"].as_str()?).ok()
}

fn typed_provider<'a>(value: &'a AnalysisValue, source: &str, name: &str, fields: &[&str]) -> Option<&'a ProviderOccurrence> {
    let AnalysisValueKind::Provider(value) = value.kind() else { return None; };
    let id = value.identity().user_id()?;
    (value.has_schema() && id.source_label() == source && id.exported_name() == name
        && value.fields().len() == fields.len() && fields.iter().all(|field| value.field(field).is_some()))
        .then_some(value)
}

fn compare_direct_aliases(
    expected: &[DirectAliasRow<'_>], actual: Option<&AnalysisValue>, parent: Option<&ProviderOccurrence>,
    proofs: &FileProofs<'_>, work: &mut usize, scratch: &mut usize, consumer: bool,
) -> DirectAliasStats {
    let mut stats = DirectAliasStats { members: expected.len(), body: [0, 0, expected.len()],
        nominal: [expected.len(), 0], consumer: false };
    let Some(parent) = parent else { return stats; };
    if !parent.has_schema() || !matches!(parent.field("owner").map(AnalysisValue::kind), Some(AnalysisValueKind::Label(owner))
        if CanonicalLabel::parse(DIRECT_VARIANT_OWNER).is_ok_and(|expected| &expected == owner)) { return stats; }
    if !matches!(parent.field("aliases").map(AnalysisValue::kind), Some(AnalysisValueKind::Dictionary(rows)) if rows.is_empty())
        || ["extra_named_deps", "proc_macro_deps"].iter().any(|name|
            !matches!(parent.field(name).map(AnalysisValue::kind), Some(AnalysisValueKind::Depset(root)) if root.is_empty()))
    { return stats; }
    let Some(AnalysisValueKind::Depset(deps)) = parent.field("deps").map(AnalysisValue::kind) else { return stats; };
    let Some(AnalysisValueKind::Depset(actual)) = actual.map(AnalysisValue::kind) else { return stats; };
    if deps.order() != DepsetOrder::Default || actual.order() != DepsetOrder::Default { return stats; }
    let mut charge = |visits, bytes| {
        let left = work.checked_sub(visits).ok_or(())?;
        let headroom = scratch.checked_sub(bytes).ok_or(())?;
        *work = left; *scratch = headroom; Ok::<(), ()>(())
    };
    let Ok(deps) = deps.to_list_charged(&mut charge) else { return stats; };
    let Ok(actual) = actual.to_list_charged(&mut charge) else { return stats; };
    if deps.len() > MAX_BUILD_INFO_ROWS || actual.len() != expected.len() { return stats; }
    let Some(left) = work.checked_sub(MAX_BUILD_INFO_ROWS) else { return stats; };
    let Some(headroom) = scratch.checked_sub(MAX_BUILD_INFO_ROWS * std::mem::size_of::<Option<&AnalysisValue>>()) else { return stats; };
    *work = left;
    *scratch = headroom;
    let mut variants = [None; MAX_BUILD_INFO_ROWS];
    let mut variant_count = 0;
    for dep in &deps {
        let Some(left) = work.checked_sub(DIRECT_VARIANT_FIELDS.len()) else { return stats; }; *work = left;
        let Some(variant) = typed_provider(dep, PROVIDER_SOURCE, "DepVariantInfo", DIRECT_VARIANT_FIELDS) else { return stats; };
        if !matches!(variant.field("crate_group_info").map(AnalysisValue::kind), Some(AnalysisValueKind::None)) { return stats; }
        let Some(info) = variant.field("crate_info") else { return stats; };
        if matches!(info.kind(), AnalysisValueKind::None) { continue; }
        variants[variant_count] = Some(info);
        variant_count += 1;
    }
    if variant_count != expected.len() { return stats; }
    stats.body = [0; 3];
    for ((wanted, value), variant) in expected.iter().zip(&actual).zip(variants.into_iter().take(variant_count)) {
        let verdict = (|| {
            let Some(left) = work.checked_sub(16) else { return Verdict::Open; }; *work = left;
            let Some(alias) = typed_provider(value, "@@rules_rust+//rust/private:rustc.bzl", "AliasableDepInfo", &["dep", "name"]) else { return Verdict::Open; };
            let Some(info) = alias.field("dep") else { return Verdict::Open; };
            let variant_bound = info.original_origin().zip(variant.and_then(AnalysisValue::original_origin))
                .is_some_and(|(origin, variant_origin)| origin.same_original(variant_origin));
            let AnalysisValueKind::Provider(info) = info.kind() else { return Verdict::Open; };
            if !info.has_schema() || !info.identity().user_id().is_some_and(|id|
                id.source_label() == PROVIDER_SOURCE && id.exported_name() == "CrateInfo") { return Verdict::Open; }
            stats.nominal[1] += usize::from(variant_bound);
            if !matches!(alias.field("name").map(AnalysisValue::kind), Some(AnalysisValueKind::String(name)) if name == wanted.name)
                || !matches!(info.field("name").map(AnalysisValue::kind), Some(AnalysisValueKind::String(name)) if name == wanted.name)
                || !matches!(info.field("owner").map(AnalysisValue::kind), Some(AnalysisValueKind::Label(owner))
                    if CanonicalLabel::parse(wanted.owner).is_ok_and(|expected| &expected == owner))
                || !matches!(info.field("metadata_supports_pipelining").map(AnalysisValue::kind), Some(AnalysisValueKind::Boolean(value)) if value == wanted.pipelining)
            { return Verdict::Different; }
            let Some(output) = info.field("output") else { return Verdict::Different; };
            let Some(metadata) = info.field("metadata") else { return Verdict::Different; };
            let output = compare_file(&wanted.output, output, proofs);
            let metadata = match &wanted.metadata {
                Some(file) => compare_file(file, metadata, proofs),
                None if matches!(metadata.kind(), AnalysisValueKind::None) => Verdict::Matched,
                None => Verdict::Different,
            };
            match (output, metadata) {
                (Verdict::Different, _) | (_, Verdict::Different) => Verdict::Different,
                (Verdict::Open, _) | (_, Verdict::Open) => Verdict::Open,
                _ => Verdict::Matched,
            }
        })();
        stats.body[verdict as usize] += 1;
    }
    stats.consumer = consumer && stats.body[0] == expected.len() && stats.nominal[1] == expected.len();
    stats
}

fn compare_crate_members(
    expected: &[CrateMember<'_>],
    outputs: &[File<'_>],
    actual: Option<&AnalysisValue>,
    proofs: &FileProofs<'_>,
    work: &mut usize,
    scratch: &mut usize,
    sources: Option<&mut crate_sources::Paired<'_>>,
) -> [usize; 3] {
    let open = [0, 0, expected.len()];
    let Some(actual) = actual else {
        return open;
    };
    let different = [0, expected.len(), 0];
    let AnalysisValueKind::Depset(root) = actual.kind() else {
        return different;
    };
    if root.order() != DepsetOrder::Default || root.element_type() != AnalysisValueType::Struct {
        return different;
    }
    let Ok(members) = root.to_list_charged(|visits, bytes| {
        let (Some(left), Some(storage)) = (work.checked_sub(visits), scratch.checked_sub(bytes)) else {
            eprintln!("DepInfo crate traversal refused {visits} visits and {bytes} bytes with {work} visits and {scratch} bytes left");
            return Err(());
        };
        *work = left;
        *scratch = storage;
        Ok::<(), ()>(())
    }) else {
        return open;
    };
    if members.len() != expected.len() || outputs.len() != expected.len() {
        return different;
    }
    let mut body = [0; 3];
    for ((wanted, file), member) in expected.iter().zip(outputs).zip(&members) {
        // One provider, four projected fields and the paired File lookup.
        let Some(left) = work.checked_sub(6) else {
            body[Verdict::Open as usize] += 1;
            continue;
        };
        *work = left;
        let verdict = (|| {
            let AnalysisValueKind::Provider(info) = member.kind() else {
                return Verdict::Open;
            };
            if !info.has_schema()
                || !info
                    .identity()
                    .user_id()
                    .is_some_and(|id| id.source_label() == PROVIDER_SOURCE && id.exported_name() == "CrateInfo")
            {
                return Verdict::Open;
            }
            let Some(AnalysisValueKind::Artifact(output)) = info.field("output").map(AnalysisValue::kind) else {
                return Verdict::Different;
            };
            let AnalysisArtifact::Derived { owner, .. } = output else {
                return Verdict::Different;
            };
            if !matches!(info.field("name").map(AnalysisValue::kind), Some(AnalysisValueKind::String(name)) if name == wanted.name)
                || !matches!(info.field("type").map(AnalysisValue::kind), Some(AnalysisValueKind::String(kind)) if kind == wanted.kind)
                || !matches!(info.field("owner").map(AnalysisValue::kind), Some(AnalysisValueKind::Label(label))
                    if label == owner.label() && CanonicalLabel::parse(file.owner).is_ok_and(|expected| &expected == label))
            {
                return Verdict::Different;
            }
            // The existing proof binds the generated File's owner, configured
            // producer and output slot to the Bazel File at this exact position.
            compare_artifact(file, output, proofs)
        })();
        body[verdict as usize] += 1;
    }
    if body[Verdict::Matched as usize] == members.len()
        && let Some(sources) = sources
    {
        sources.compare(&members, work);
    }
    body
}

fn compare_build_infos(
    order: DepsetOrder,
    expected: &[BuildInfoRow<'_>],
    actual: Option<&AnalysisValue>,
    proofs: &FileProofs<'_>,
    work: &mut usize,
    scratch: &mut usize,
    stats: &mut BuildInfoStats,
) -> Verdict {
    stats.members += expected.len();
    stats.nominal[0] += expected.iter().filter(|row| row.bazel_nominal).count();
    let any_nominal_open = expected.iter().any(|row| {
        !row.bazel_nominal || row.fields.iter().any(|field| matches!(field, Field::Open))
    });
    let mut unresolved = |verdict| {
        stats.body[Verdict::Open as usize] += expected.len();
        if any_nominal_open { Verdict::Open } else { verdict }
    };
    let Some(AnalysisValueKind::Depset(root)) = actual.map(AnalysisValue::kind) else {
        return unresolved(if actual.is_some() { Verdict::Different } else { Verdict::Open });
    };
    if root.order() != order || root.element_type() != AnalysisValueType::Struct {
        return unresolved(Verdict::Different);
    }
    let Ok(actual) = root.to_list_charged(|visits, bytes| {
        let left = work.checked_sub(visits).ok_or(())?;
        let storage = scratch.checked_sub(bytes).ok_or(())?;
        *work = left;
        *scratch = storage;
        Ok::<(), ()>(())
    }) else {
        return unresolved(Verdict::Open);
    };
    if actual.len() != expected.len() {
        return unresolved(Verdict::Different);
    }
    let identity = slug_build_api_v2::ProviderIdentity::user(
        ProviderId::new(PROVIDER_SOURCE, "BuildInfo").expect("pinned BuildInfo"),
    );
    let mut verdict = Verdict::Matched;
    let mut nominal_open = any_nominal_open;
    for (row, member) in expected.iter().zip(&actual) {
        let Some(left) = work.checked_sub(1 + BUILD_INFO_FIELDS.len()) else {
            stats.body[Verdict::Open as usize] += 1;
            nominal_open = true;
            continue;
        };
        *work = left;
        let AnalysisValueKind::Provider(provider) = member.kind() else {
            stats.body[Verdict::Open as usize] += 1;
            nominal_open = true;
            continue;
        };
        let slug_nominal = provider.identity() == &identity && provider.has_schema();
        stats.nominal[1] += usize::from(slug_nominal);
        nominal_open |= !slug_nominal;
        let mut body = Verdict::Matched;
        if provider.fields().len() != BUILD_INFO_FIELDS.len() {
            body = Verdict::Different;
        } else {
            for (index, (name, evidence)) in BUILD_INFO_FIELDS.iter().zip(&row.fields).enumerate() {
                let member = provider.field(name).map_or(Verdict::Different, |value| {
                    compare_field(evidence, value, proofs, work, scratch, if index == 0 { 2 } else { 0 }, false)
                });
                if member == Verdict::Different {
                    body = Verdict::Different;
                } else if member == Verdict::Open && body == Verdict::Matched {
                    body = Verdict::Open;
                }
            }
        }
        stats.body[body as usize] += 1;
        stats.complete += usize::from(row.bazel_nominal && slug_nominal && body == Verdict::Matched);
        if body == Verdict::Different {
            verdict = Verdict::Different;
        } else if body == Verdict::Open && verdict == Verdict::Matched {
            verdict = Verdict::Open;
        }
    }
    if nominal_open { Verdict::Open } else { verdict }
}

pub(super) struct DepInfoInputs<'a> {
    configuration: &'a str,
    graph_sha: &'a Value,
    sidecar_sha: &'a Value,
    labels: BTreeSet<&'a str>,
    records: Vec<Value>,
    crate_sources: Option<crate_sources::Capture<'a>>,
    build_infos: bool,
    direct_variants: bool,
}

pub(super) struct SelectedRows<'a>(Rows<'a>);

impl<'a> SelectedRows<'a> {
    pub(super) fn files(&self) -> impl Iterator<Item = &File<'a>> {
        self.0.values().flatten().flatten().flat_map(all_files)
    }

    pub(super) fn bazel_files(&self) -> BazelFiles<'a> {
        BazelFiles::from_rows(&self.0)
    }
}

#[derive(Clone, Copy)]
pub(super) struct PairedAquery<'a> {
    pub(super) evaluation: &'a BuildCommandEvaluation,
    pub(super) bazel: &'a edges::EdgeGraph,
    pub(super) slug: &'a edges::EdgeGraph,
    pub(super) bazel_tokens: &'a edges::ConfigurationTokens,
    pub(super) counterparts: &'a [usize],
    pub(super) proof: &'a Value,
    pub(super) bazel_files: &'a BazelFiles<'a>,
}

/// Owns the admitted native handles and borrows only the bounded DepInfo rows.
pub(super) struct PairedDepInfo<'a> {
    origin: &'a DepInfoInputs<'a>,
    rows: &'a SelectedRows<'a>,
    slug_configuration: String,
    owners: BTreeMap<CanonicalLabel, (&'a str, ConfiguredTargetKey)>,
    proofs: FileProofs<'a>,
    work: usize,
    direct_alias_consumer: Option<[u8; 32]>,
    crate_sources: Option<crate_sources::Paired<'a>>,
    scratch: usize,
}

/// Same selected configuration and exact Aquery File joins for a bounded
/// provider field comparison. No accepted graph borrow escapes the join.
pub(super) struct PairedProviderFiles<'a> {
    pub(super) slug_configuration: String,
    pub(super) owners: BTreeMap<CanonicalLabel, (&'a str, ConfiguredTargetKey)>,
    pub(super) proofs: FileProofs<'a>,
    pub(super) work: usize,
}

pub(super) fn pair_provider_files<'r>(
    configuration: &str,
    labels: &BTreeSet<&'r str>,
    expected_files: BTreeSet<&'r File<'r>>,
    aquery: PairedAquery<'_>,
) -> Result<PairedProviderFiles<'r>, &'static str> {
    let PairedAquery {
        evaluation,
        bazel,
        slug,
        bazel_tokens,
        counterparts,
        proof,
        bazel_files,
    } = aquery;
    if proof["edges_equal"] != true || proof["source_exec_paths"]["edges_equal"] != true {
        return Err("incomplete_action_pairing");
    }
    if bazel_files.path_limit {
        return Err("generated_file_path_limit");
    }
    let pairs = items(&proof["configuration_pairs"]).unwrap();
    let slug_configuration = pairs
        .iter()
        .find_map(|pair| {
            let [left, right] = pair.as_array()?.as_slice() else {
                return None;
            };
            (left.as_str()? == configuration)
                .then(|| right.as_str())
                .flatten()
        })
        .ok_or("missing_configuration_pair")?;
    let bazel_checksum = checksum(configuration).unwrap();
    assert_eq!(bazel.actions.len(), counterparts.len());
    let actions: Vec<_> = evaluation
        .analyses()
        .flat_map(|node| node.actions())
        .collect();
    assert_eq!(actions.len(), slug.actions.len());
    let mut owners = BTreeMap::<CanonicalLabel, (&str, ConfiguredTargetKey)>::new();
    for (left, &right) in bazel.actions.iter().zip(counterparts) {
        let Some(&selected) = labels.get(left.owner.as_str()) else {
            continue;
        };
        if bazel_tokens.token(left.config_id) != Some(&bazel_checksum) {
            continue;
        }
        let owner = actions[right].context().owner();
        let matches_configuration = owner
            .configuration()
            .slug_configuration()
            .is_some_and(|config| config.projection().display_token() == slug_configuration);
        if !matches_configuration || owner.label().to_string() != selected {
            return Err("paired_owner_identity");
        }
        if let Some((_, prior)) = owners.get(owner.label()) {
            if prior != owner {
                return Err("ambiguous_paired_owner");
            }
        } else {
            owners.insert(owner.label().clone(), (selected, owner.clone()));
        }
    }
    if owners.len() != labels.len() {
        return Err("missing_paired_owner");
    }

    let mut sources: BTreeMap<_, _> = expected_files
        .iter()
        .filter(|file| file.source)
        .map(|file| (file.path, 0))
        .collect();
    for (which, paths) in [(1, &bazel.source_paths), (2, &slug.source_paths)] {
        for path in paths {
            if let Some(mask) = sources.get_mut(path.as_str()) {
                *mask |= which;
            }
        }
    }
    let mut work = edges::MAX_INPUT_WORK;
    let joins = FileJoins {
        bazel,
        slug,
        counterparts,
        outputs: bazel_files,
        actions: &actions,
        sources,
    };
    let proofs: FileProofs<'_> = expected_files
        .into_iter()
        .map(|file| (file, joins.prove(file, &mut work)))
        .collect();
    Ok(PairedProviderFiles {
        slug_configuration: slug_configuration.to_owned(),
        owners,
        proofs,
        work,
    })
}

impl<'a> DepInfoInputs<'a> {
    pub(super) fn read(manifest: &'a Value) -> Self {
        assert!(fixture::is_installed_bootstrap(manifest));
        let sidecar = &manifest["dep_info_observable"];
        let direct_variants = sidecar["scope"] == DIRECT_VARIANT_SECTION;
        let build_infos = direct_variants || sidecar["scope"] == BUILD_INFO_SECTION;
        assert_eq!(sidecar["scope"], if direct_variants { DIRECT_VARIANT_SECTION } else if build_infos { BUILD_INFO_SECTION } else { SECTION });
        assert_eq!(sidecar["formatter_sha256"], if direct_variants { DIRECT_VARIANT_FORMATTER_SHA256 } else if build_infos { BUILD_INFO_FORMATTER_SHA256 } else { FORMATTER_SHA256 });
        assert_eq!(
            sidecar["configuration_flags"],
            manifest["configuration_flags"]
        );
        assert_eq!(
            sidecar["bazel_graph_sha256"],
            manifest["bazel_graph_sha256"]
        );
        let graph_path = Path::new(manifest["bazel_graph"].as_str().unwrap());
        let dep_path = Path::new(sidecar["path"].as_str().unwrap());
        assert_eq!(dep_path.parent(), graph_path.parent());
        assert_eq!(
            dep_path.file_name().unwrap(),
            "bazel-dep-info-observable.jsonl"
        );
        let configuration = text(&sidecar["configuration"]).unwrap();
        checksum(configuration).unwrap();
        let selected = items(&sidecar["labels"]).unwrap();
        assert!((1..=MAX_LABELS).contains(&selected.len()));
        let labels: BTreeSet<_> = selected.iter().map(|label| text(label).unwrap()).collect();
        assert_eq!(selected.len(), labels.len());
        assert!(labels.iter().all(|selected| label(selected)));
        let bytes = fixture::read_pinned(sidecar, "path", "sha256", MAX_WIRE as u64);
        let records = records(&bytes).unwrap();
        let dep_bytes = bytes.len();
        drop(bytes);
        let crate_sources = sidecar.get("crate_sources").map(|entry| {
            assert!(direct_variants, "crate sources require configured DepInfo");
            crate_sources::Capture::read(entry, graph_path, dep_bytes)
        });
        Self {
            configuration,
            graph_sha: &manifest["bazel_graph_sha256"],
            sidecar_sha: &sidecar["sha256"],
            labels,
            records,
            crate_sources,
            build_infos,
            direct_variants,
        }
    }

    pub(super) fn rows(&self) -> SelectedRows<'_> {
        SelectedRows(read_rows(&self.records, &self.labels, self.build_infos, self.direct_variants).unwrap())
    }

    pub(super) fn pair<'r>(
        &'r self,
        rows: &'r SelectedRows<'r>,
        aquery: PairedAquery<'_>,
    ) -> Result<PairedDepInfo<'r>, &'static str> {
        let expected_files = rows.0.values().flatten().flatten().flat_map(all_files).collect();
        // The v5 capture admits only the configured cache owner. Carry the
        // independently recomputed digest across the Aquery/Cquery boundary.
        let direct_alias_consumer = rows.0.values().flatten().find_map(|fields| match &fields[1] {
            Field::DirectAliases(rows) if self.direct_variants => direct_alias_roles(
                rows,
                aquery.bazel_files,
                &aquery.proof["cache_rustc_contributor_groups"],
            ),
            _ => None,
        });
        let PairedProviderFiles { slug_configuration, owners, proofs, mut work } =
            pair_provider_files(self.configuration, &self.labels, expected_files, aquery)?;
        let mut scratch = MAX_WIRE;
        let crate_sources = self.crate_sources.as_ref().map(|capture| {
            capture.pair(rows, &aquery, &mut work, &mut scratch)
        }).transpose()?;
        Ok(PairedDepInfo {
            origin: self, rows, slug_configuration, owners, proofs, work, direct_alias_consumer,
            crate_sources, scratch,
        })
    }

    pub(super) fn report_open(&self, reason: &'static str) {
        println!(
            "SLUG_CQUERY_DEP_INFO_REFUSAL {}",
            json!({
                "bazel_capture_sha256": self.sidecar_sha,
                "bazel_graph_sha256": self.graph_sha,
                "configuration": self.configuration,
                "selected_rows": self.labels.len(),
                "reason": reason,
            })
        );
    }
}

pub(super) fn with_cquery<T>(
    inputs: &fixture::FixtureInputs,
    compare: impl FnOnce(&crate::runtime::CqueryCommandEvaluation) -> T,
) -> Result<T, &'static str> {
    let cquery = inputs.try_prepare_bootstrap_cquery()?;
    let evaluation = match cquery.terminal().as_ref().as_ref() {
        Ok(evaluation) => evaluation,
        Err(error @ CqueryCommandError::Infrastructure(_)) => {
            panic!("protected Cquery terminal failed: {error}");
        }
        Err(_) => return Err("cquery_evaluation_refused"),
    };
    if evaluation.analyses().len() > 32_768 {
        return Err("cquery_analysis_limit");
    }
    Ok(compare(evaluation))
}

impl PairedDepInfo<'_> {
    pub(super) fn finish(self, inputs: &fixture::FixtureInputs) -> Result<(), &'static str> {
        with_cquery(inputs, |evaluation| self.compare(evaluation))?
    }

    pub(super) fn compare(self, evaluation: &crate::runtime::CqueryCommandEvaluation) -> Result<(), &'static str> {
        let Self {
            origin,
            rows,
            slug_configuration,
            owners,
            proofs,
            mut work,
            direct_alias_consumer,
            mut crate_sources,
            mut scratch,
        } = self;
        if evaluation.analyses().len() > 32_768 {
            return Err("cquery_analysis_limit");
        }
        let provider_id = ProviderId::new(PROVIDER_SOURCE, "DepInfo").unwrap();
        let mut seen = BTreeSet::new();
        let mut counts = [[0usize; 3]; FIELDS.len()];
        let mut build_stats = BuildInfoStats::default();
        let mut alias_stats = DirectAliasStats::default();
        let mut crate_members = [0usize; 3];
        let crate_id = ProviderId::new(PROVIDER_SOURCE, "CrateInfo").unwrap();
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
            assert!(seen.insert(selected), "duplicate exact Slug DepInfo node");
            let provider = analysis.providers().user(&provider_id).filter(|provider| {
                analysis.kind() == &ConfiguredNodeKind::Rule
                    && analysis.actual_configured_target() == Some(key)
                    && provider.fields().len() == FIELDS.len()
                    && FIELDS.iter().all(|name| provider.field(name).is_some())
            });
            let evidence = rows.0[selected].as_ref();
            for (index, name) in FIELDS.iter().enumerate() {
                let verdict = match (provider.and_then(|provider| provider.field(name)), evidence) {
                    (actual, Some(fields)) if matches!(&fields[index], Field::DirectAliases(..)) => {
                        let Field::DirectAliases(rows) = &fields[index] else { unreachable!() };
                        alias_stats = compare_direct_aliases(rows, actual,
                            analysis.providers().user(&crate_id), &proofs, &mut work, &mut scratch, direct_alias_consumer.is_some());
                        // Only the consumed alias projection is proved here.
                        // Nested complete CrateInfo/DepInfo/CcInfo remains open.
                        Verdict::Open
                    }
                    (actual, Some(fields)) if matches!(&fields[index], Field::BuildInfos(..)) => {
                        let Field::BuildInfos(order, rows) = &fields[index] else { unreachable!() };
                        compare_build_infos(*order, rows, actual, &proofs, &mut work, &mut scratch, &mut build_stats)
                    }
                    (Some(value), Some(fields)) => compare_field(
                        &fields[index],
                        value,
                        &proofs,
                        &mut work,
                        &mut scratch,
                        index,
                        origin.direct_variants,
                    ),
                    _ => Verdict::Open,
                };
                counts[index][verdict as usize] += 1;
            }
            // The v5 capture has exactly one configured owner. Its compact
            // projection can reuse field 4 only after that entire order matched.
            if let Some(fields) = evidence
                && let Field::CrateMembers(members) = &fields[5]
            {
                let actual = provider
                    .filter(|_| counts[4][Verdict::Matched as usize] == 1)
                    .and_then(|provider| provider.field(FIELDS[5]));
                let before = (work, scratch);
                crate_members = compare_crate_members(
                    members, files(&fields[4]), actual, &proofs, &mut work, &mut scratch,
                    crate_sources.as_mut(),
                );
                eprintln!(
                    "DepInfo crate projection used {} visits and {} bytes, leaving {work} visits and {scratch} bytes",
                    before.0 - work, before.1 - scratch,
                );
            }
        }
        if seen.len() != rows.0.len() || !seen.iter().all(|selected| rows.0.contains_key(selected))
        {
            return Err("missing_cquery_owner");
        }
        let matched = counts.iter().all(|field| field[0] == seen.len());
        println!(
            "SLUG_CQUERY_DEP_INFO_ACTION_PAIRING {}",
            json!({
                "production_edge_profile": "installed_bootstrap",
                "bazel_graph_sha256": origin.graph_sha,
                "edges_equal": true,
                "source_exec_paths": {"edges_equal": true},
                "configuration_pairs": [[origin.configuration, slug_configuration]],
            }),
        );
        let mut report = json!({
                "matched": matched,
                "bazel_capture_sha256": origin.sidecar_sha,
                "bazel_graph_sha256": origin.graph_sha,
                "configured_rows": seen.len(),
                "configuration_pair": [origin.configuration, slug_configuration],
                "fields": FIELDS.iter().zip(counts).map(|(name, [matched, different, open])|
                    (name, json!({"matched": matched, "different": different, "open": open})))
                    .collect::<BTreeMap<_, _>>(),
        });
        if origin.build_infos {
            report["build_info_members"] = json!({
                "members": build_stats.members,
                "body": build_stats.body,
                "nominal": build_stats.nominal,
                "complete": build_stats.complete,
            });
        }
        if origin.direct_variants {
            if let Some(sources) = crate_sources {
                report["crate_sources"] = sources.report();
            }
            report["transitive_crate_members"] = json!({
                "members": crate_members.iter().sum::<usize>(),
                "body": crate_members,
            });
            report["direct_alias_members"] = json!({
                "members":alias_stats.members, "body":alias_stats.body,
                "nominal":alias_stats.nominal, "consumer":alias_stats.consumer,
            });
            if alias_stats.consumer && let Some(digest) = direct_alias_consumer {
                report["direct_alias_members"]["roles_sha256"] = json!(hex::encode(digest));
            }
        }
        println!("SLUG_CQUERY_DEP_INFO_OBSERVABLE {report}");
        Ok(())
    }
}

#[test]
#[ignore = "requires the reviewed installed bootstrap and pinned Bazel Cquery and Aquery graphs"]
fn installed_bootstrap_observable_dep_info_comparison() {
    let manifest = fixture::manifest();
    let dep_info = DepInfoInputs::read(&manifest);
    let rows = dep_info.rows();
    let mut bazel_files = rows.bazel_files();
    let mut bazel_tokens = edges::ConfigurationTokens::default();
    let bazel = bazel::collect_bazel_dep_info_edges(
        &fixture::bazel_graph(&manifest),
        &mut bazel_tokens,
        &mut bazel_files,
    )
    .unwrap();
    assert!(
        !bazel_files.path_limit,
        "DepInfo generated File proof path byte limit"
    );
    let inputs = fixture::bootstrap_inputs(&manifest);
    let aquery = inputs.prepare_bootstrap_aquery(false);
    let evaluation = aquery.terminal().evaluation.as_ref().as_ref().unwrap();
    let mut slug_tokens = edges::ConfigurationTokens::default();
    let slug = slug_edges::collect_slug_edges_with_roles(evaluation, Some(&mut slug_tokens), None)
        .unwrap();
    let (proof, counterparts) = edges::compare_generated_edges_with_configurations(
        &bazel,
        &slug,
        &bazel_tokens,
        &slug_tokens,
    )
    .unwrap();
    let paired = dep_info
        .pair(
            &rows,
            PairedAquery {
                evaluation,
                bazel: &bazel,
                slug: &slug,
                bazel_tokens: &bazel_tokens,
                counterparts: &counterparts,
                proof: &proof,
                bazel_files: &bazel_files,
            },
        )
        .unwrap();
    drop((
        aquery,
        bazel,
        slug,
        bazel_tokens,
        slug_tokens,
        proof,
        counterparts,
        bazel_files,
    ));
    paired.finish(&inputs).unwrap();
}

#[test]
fn observable_dep_info_refuses_nested_and_ambiguous_evidence() {
    use crate::runtime::dice::NativeDemandSessionError as Demand;
    use crate::runtime::dice::source_service::SourceServiceError as Source;

    let pressure = Source::RetainedBytes { used: 9, requested: 2, limit: 10 };
    assert!(fixture::cquery_preparation_capacity_refusal(&Demand::SourceService(pressure)));
    let wrapped = anyhow::Error::new(Demand::SourceService(pressure)).context("redacted phase");
    assert!(fixture::cquery_preparation_capacity_refusal(&Demand::Computation(wrapped)));
    assert!(!fixture::cquery_preparation_capacity_refusal(&Demand::SourceService(Source::WorkDeadline)));
    assert!(!fixture::cquery_preparation_capacity_refusal(&Demand::SourceService(Source::ForeignScope)));
    assert!(!fixture::cquery_preparation_capacity_refusal(&Demand::Restoration(
        anyhow::Error::new(pressure),
    )));
    let nonempty = json!([
        "depset",
        "default",
        [["@@//:x", "", "x", true, false, false]]
    ]);
    assert!(field(5, &nonempty).is_err());
    let refusal = json!(["open", "nested_identity_unavailable", 1, 0]);
    assert!(matches!(field(5, &refusal), Ok(Field::Open)));
    assert!(field(2, &refusal).is_err());
    let empty = json!(["depset", "postorder", []]);
    assert!(
        matches!(field(5, &empty), Ok(Field::Depset(DepsetOrder::Postorder, files)) if files.is_empty())
    );
    let mut paths = BazelFiles {
        paths: BTreeMap::from([("bazel-out/a/bin/file", FileSlot::Missing)]),
        bin_names: BTreeSet::from(["file"]),
        path_bytes_left: MAX_WIRE,
        path_limit: false,
    };
    paths.record("bazel-out/b/bin/file", 2, 0, false);
    assert!(matches!(
        paths.paths["bazel-out/a/bin/file"],
        FileSlot::Missing
    ));
    paths.record("bazel-out/a/bin/file", 1, 1, false);
    assert!(matches!(
        paths.paths["bazel-out/a/bin/file"],
        FileSlot::Unique(Declaration {
            action: 1,
            slot: 1,
            ..
        })
    ));
    paths.path_bytes_left = 1;
    paths.record_components(&["bazel-out", "a", "bin", "file"], 2, 0, false);
    assert!(paths.path_limit);
    assert!(!paths.requests(&OutputPath::Bin("file".into())));
    assert_eq!(paths.path_bytes_left, 1);
    assert!(matches!(
        paths.paths["bazel-out/a/bin/file"],
        FileSlot::Unique(_)
    ));
    paths.record("bazel-out/a/bin/file", 2, 0, false);
    assert!(matches!(
        paths.paths["bazel-out/a/bin/file"],
        FileSlot::Ambiguous
    ));
}


#[test]
fn observable_solib_file_joins_require_exact_target_and_native_owner() {
    use std::sync::Arc;
    use slug_analysis_v2::{ConfigurationKey, ConfiguredActionOwnerContext, ConfiguredNodeResult};
    use slug_build_api_v2::{ActionKind, ActionOutput, ActionSpec, ProviderCollection, RunfilesPackageDepset, SolibSymlinkSpec};
    use super::inventory::ConfigurationRole;
    use edges::{EdgeAction, EdgeGraph, InputRef};

    let root = crate::runtime::configured_output::test_root();
    let key = |label| ConfiguredTargetKey::new(
        CanonicalLabel::parse(label).unwrap(),
        ConfigurationKey::from_slug(root.configuration().clone()),
    );
    let node = |key: ConfiguredTargetKey, spec: ActionSpec| {
        let context = ConfiguredActionOwnerContext::unresolved_default(key.clone()).unwrap();
        ConfiguredNodeResult::new_rule(
            key,
            ProviderCollection::from_values(Vec::new(), false).unwrap(),
            None,
            RunfilesPackageDepset::empty(),
        ).with_action_specs(vec![spec], vec![Arc::new(context)]).unwrap()
    };
    let library_key = key("@@//:library");
    let solib_key = key("@@//:consumer");
    let target = ActionOutput::new(root.clone(), "pkg/libexample.so", ActionOutputKind::File);
    let target_action = || ActionSpec::new(ActionKind::Write { content: "library".into(), is_executable: false },
        "FileWrite", vec![target.clone()]);
    let library_node = node(library_key.clone(), target_action());
    let foreign_node = node(key("@@//:foreign"), target_action());
    let spec = SolibSymlinkSpec::new(AnalysisArtifact::Derived { owner: library_key.artifact_owner(), output: target.clone() },
        root, "_solib_k8", solib_key.label(), false, false).unwrap();
    let native_file = AnalysisArtifact::Derived { owner: solib_key.artifact_owner(), output: spec.output().clone() };
    let slug_path = spec.output().root_relative_path().to_owned();
    let solib_node = node(solib_key, ActionSpec::solib_symlink(spec));
    let bazel_path = "_solib_k8/libST-16a2a7ce0b74_pkg_Slibexample.so";
    let bazel_name = edges::portable_solib_output(target.root_relative_path(), bazel_path, Some("k8-opt-ST-16a2a7ce0b74")).unwrap();
    let slug_name = edges::portable_solib_output(target.root_relative_path(), &slug_path, None).unwrap();
    assert_eq!(bazel_name, slug_name);
    let action = |owner: &str, owner_id, family: &str, path: &str| EdgeAction {
        owner: owner.to_owned(), owner_id, config_id: 1, role: ConfigurationRole::Target,
        family: family.to_owned(), outputs: vec![OutputPath::Bin(path.to_owned())],
        solib_portable_output: None, inputs: Some(Box::default()), source_inputs: Box::default(),
        source_symlink: None, repeated: 0,
    };
    let graph = |path: &str, portable| {
        let mut solib = action("@@//:consumer", 1, "SolibSymlink", path);
        solib.solib_portable_output = Some(portable);
        solib.inputs = Some(vec![InputRef::Produced { action: 0, output: 0 }.pack().unwrap()].into_boxed_slice());
        EdgeGraph { actions: vec![action("@@//:library", 0, "FileWrite", target.root_relative_path()), solib],
            source_paths: Vec::new(), source_visits: 0 }
    };
    let bazel = graph(bazel_path, bazel_name);
    let slug = graph(&slug_path, slug_name.clone());
    let (report, counterparts) = edges::compare_generated_edges_and_pair(&bazel, &slug).unwrap();
    assert_eq!(report["edges_equal"], true);
    assert_eq!(counterparts, [0, 1]);
    let root = "bazel-out/k8-opt-ST-16a2a7ce0b74/bin";
    let path = format!("{root}/{bazel_path}");
    let expected = File { owner: "@@//:consumer", root, path: &path, source: false, directory: false, symlink: false };
    let mut outputs = BazelFiles { paths: BTreeMap::from([(expected.path, FileSlot::Missing)]),
        bin_names: BTreeSet::from([bazel_path]), path_bytes_left: MAX_WIRE, path_limit: false };
    outputs.record(expected.path, 1, 0, false);
    let declarations = [&library_node.actions()[0], &solib_node.actions()[0]];
    let foreign = [&foreign_node.actions()[0], &solib_node.actions()[0]];
    let mut wrong_target = graph(&slug_path, slug_name);
    wrong_target.actions[1].inputs = Some(vec![InputRef::Produced { action: 0, output: 1 }.pack().unwrap()].into_boxed_slice());
    let mut joins = FileJoins { bazel: &bazel, slug: &slug, counterparts: &counterparts,
        outputs: &outputs, actions: &declarations, sources: BTreeMap::new() };
    let mut work = 2;
    assert_eq!(joins.prove(&expected, &mut work), Some(native_file.clone()));
    assert_eq!(work, 0);
    assert!(joins.prove(&expected, &mut 1).is_none());
    joins.actions = &foreign;
    assert!(joins.prove(&expected, &mut 2).is_none());
    joins.actions = &declarations;
    joins.slug = &wrong_target;
    assert!(joins.prove(&expected, &mut 2).is_none());
    joins.slug = &slug;
    assert!(joins.prove(&File { owner: "@@//:foreign", ..expected }, &mut 2).is_none());
}

#[test]
fn observable_dep_info_requires_structural_file_join_and_order() {
    use slug_build_api_v2::AnalysisDepset;

    let source = |name| AnalysisArtifact::Source(CanonicalLabel::parse(name).unwrap());
    let a = source("@@//:a");
    let b = source("@@//:b");
    let row = |owner: &'static str, path: &'static str| File {
        owner,
        root: "",
        path,
        source: true,
        directory: false,
        symlink: false,
    };
    let other = row("@@//:a", "wrong");
    let expected = Field::Depset(
        DepsetOrder::Postorder,
        vec![row("@@//:a", "a"), row("@@//:b", "b")],
    );
    let [left, right] = files(&expected) else {
        unreachable!();
    };
    let proofs = BTreeMap::from([(left, Some(a.clone())), (right, Some(b.clone()))]);
    assert_eq!(
        compare_file(&other, &AnalysisValue::artifact(a.clone()), &proofs),
        Verdict::Open
    );
    let projected = |order, inputs: [AnalysisArtifact; 2]| {
        AnalysisValue::depset(
            AnalysisDepset::new(
                order,
                inputs.into_iter().map(AnalysisValue::artifact).collect(),
                Vec::new(),
            )
            .unwrap(),
        )
    };
    let compare =
        |value: &AnalysisValue| compare_field(&expected, value, &proofs, &mut 500, &mut 8192, 2, true);
    assert_eq!(
        compare(&projected(DepsetOrder::Postorder, [a.clone(), b.clone()])),
        Verdict::Matched
    );
    assert_eq!(
        compare(&projected(DepsetOrder::Postorder, [b.clone(), a.clone()])),
        Verdict::Different
    );
    assert_eq!(
        compare(&projected(DepsetOrder::Preorder, [a, b])),
        Verdict::Different
    );
}


#[test]
fn observable_build_info_members_keep_body_and_nominal_proofs_independent() {
    use slug_build_api_v2::{AnalysisDepset, ProviderIdentity, ProviderOccurrence};
    let a = AnalysisArtifact::Source(CanonicalLabel::parse("@@//:a").unwrap());
    let b = AnalysisArtifact::Source(CanonicalLabel::parse("@@//:b").unwrap());
    let raw = json!(["build_infos", "default", [[true, [
        ["depset", "postorder", [["@@//:a", "", "a", true, false, false],
                                 ["@@//:b", "", "b", true, false, false]]],
        ["none"], ["file", ["@@//:a", "", "a", true, false, false]],
        ["none"], ["none"], ["none"], ["none"]
    ]]]]);
    assert!(field_with_build_infos(3, &raw, false).is_err());
    let mut expected = field_with_build_infos(3, &raw, true).unwrap();
    let actual = |name: &str, reverse: bool| {
        let files = if reverse { [b.clone(), a.clone()] } else { [a.clone(), b.clone()] };
        let build = ProviderOccurrence::new(
            ProviderIdentity::user(ProviderId::new(PROVIDER_SOURCE, name).unwrap()),
            [
                ("compile_data", AnalysisValue::depset(AnalysisDepset::new(
                    DepsetOrder::Postorder, files.into_iter().map(AnalysisValue::artifact).collect(), Vec::new()
                ).unwrap())),
                ("dep_env", AnalysisValue::none()),
                ("flags", AnalysisValue::artifact(a.clone())),
                ("link_search_paths", AnalysisValue::none()),
                ("linker_flags", AnalysisValue::none()),
                ("out_dir", AnalysisValue::none()),
                ("rustc_env", AnalysisValue::none()),
            ],
        ).with_schema_classification(true);
        AnalysisValue::depset(AnalysisDepset::new(
            DepsetOrder::Default, vec![AnalysisValue::provider(build)], Vec::new(),
        ).unwrap())
    };
    let compare = |expected: &Field<'_>, actual: &AnalysisValue, missing: bool| {
        let proofs: FileProofs<'_> = all_files(expected).map(|file| {
            let artifact = if missing && file.path == "b" { None }
                else if file.path == "a" { Some(a.clone()) } else { Some(b.clone()) };
            (file, artifact)
        }).collect();
        let Field::BuildInfos(order, rows) = expected else { unreachable!() };
        let mut stats = BuildInfoStats::default();
        let mut work = 1000;
        let mut scratch = MAX_WIRE;
        let verdict = compare_build_infos(*order, rows, Some(actual), &proofs, &mut work, &mut scratch, &mut stats);
        (verdict, stats.body, stats.nominal, stats.complete)
    };
    assert_eq!(compare(&expected, &actual("BuildInfo", false), false),
        (Verdict::Matched, [1,0,0], [1,1], 1));
    assert_eq!(compare(&expected, &actual("Foreign", false), false),
        (Verdict::Open, [1,0,0], [1,0], 0));
    assert_eq!(compare(&expected, &actual("BuildInfo", true), false),
        (Verdict::Different, [0,1,0], [1,1], 0));
    assert_eq!(compare(&expected, &actual("BuildInfo", false), true),
        (Verdict::Open, [0,0,1], [1,1], 0));
    let Field::BuildInfos(_, rows) = &mut expected else { unreachable!() };
    rows[0].bazel_nominal = false;
    assert_eq!(compare(&expected, &actual("BuildInfo", false), false),
        (Verdict::Open, [1,0,0], [0,1], 0));
}


#[test]
fn direct_alias_projection_requires_nominal_generated_roles_and_exact_order() {
    let output = json!(["@@//pkg:crate", "bazel-out/cfg/bin", "bazel-out/cfg/bin/pkg/lib.rlib", false, false, false]);
    let raw = json!(["direct_aliases", "default", [["crate", "@@//pkg:crate", output, null, false]]]);
    let field = field_with_direct_variants(1, &raw, true, true).unwrap();
    let Field::DirectAliases(rows) = &field else { panic!("alias rows"); };
    assert_eq!(rows.len(), 1);
    assert_eq!(all_files(&field).count(), 1);
    assert!(field_with_direct_variants(1, &raw, true, false).is_err());
    assert!(field_with_direct_variants(5, &raw, true, true).is_err());
    let bad = json!(["direct_aliases", "default", [["crate", "@@//other:crate", output, null, false]]]);
    assert!(field_with_direct_variants(1, &bad, true, true).is_err());
    let stats = compare_direct_aliases(rows, None, None, &BTreeMap::new(), &mut 128, &mut 128, true);
    assert_eq!(stats.members, 1);
    assert_eq!(stats.body, [0,0,1]);
    assert_eq!(stats.nominal, [1,0]);
    assert!(!stats.consumer);
    // The complete consumed field body can match without proving the
    // retained direct-variant occurrence relation. Do not award consumer
    // credit in this independently allocated synthetic fixture.
    use slug_analysis_v2::ConfigurationKey;
    use slug_build_api_v2::{ActionOutput, AnalysisDepset, ProviderIdentity};
    let root = crate::runtime::configured_output::test_root();
    let key = ConfiguredTargetKey::new(CanonicalLabel::parse("@@//pkg:crate").unwrap(),
        ConfigurationKey::from_slug(root.configuration().clone()));
    let output = AnalysisArtifact::Derived { owner: key.artifact_owner(),
        output: ActionOutput::new(root, "pkg/lib.rlib", ActionOutputKind::File) };
    let proofs = BTreeMap::from([(&rows[0].output, Some(output.clone()))]);
    let provider = |source, id, fields: Vec<(&str, AnalysisValue)>| ProviderOccurrence::new(
        ProviderIdentity::user(ProviderId::new(source, id).unwrap()), fields,
    ).with_schema_classification(true);
    let info = AnalysisValue::provider(provider(PROVIDER_SOURCE, "CrateInfo", vec![
        ("name", AnalysisValue::string("crate")),
        ("owner", AnalysisValue::label(CanonicalLabel::parse("@@//pkg:crate").unwrap())),
        ("output", AnalysisValue::artifact(output)),
        ("metadata", AnalysisValue::none()),
        ("metadata_supports_pipelining", AnalysisValue::boolean(false)),
    ]));
    let alias = AnalysisValue::provider(provider("@@rules_rust+//rust/private:rustc.bzl", "AliasableDepInfo", vec![
        ("dep", info.clone()), ("name", AnalysisValue::string("crate")),
    ]));
    let variant = AnalysisValue::provider(provider(PROVIDER_SOURCE, "DepVariantInfo", vec![
        ("build_info", AnalysisValue::none()), ("cc_info", AnalysisValue::none()),
        ("crate_group_info", AnalysisValue::none()), ("crate_info", info),
        ("dep_info", AnalysisValue::none()),
    ]));
    let depset = |members| AnalysisValue::depset(AnalysisDepset::new(DepsetOrder::Default, members, Vec::new()).unwrap());
    let parent = provider(PROVIDER_SOURCE, "CrateInfo", vec![
        ("owner", AnalysisValue::label(CanonicalLabel::parse(DIRECT_VARIANT_OWNER).unwrap())),
        ("aliases", AnalysisValue::dictionary(Vec::<(AnalysisValue, AnalysisValue)>::new()).unwrap()),
        ("extra_named_deps", depset(Vec::new())), ("proc_macro_deps", depset(Vec::new())),
        ("deps", depset(vec![variant])),
    ]);
    let stats = compare_direct_aliases(rows, Some(&depset(vec![alias])), Some(&parent), &proofs, &mut 4096, &mut 8192, true);
    assert_eq!(stats.body, [1,0,0]);
    assert_eq!(stats.nominal, [1,0]);
    assert!(!stats.consumer);
}

#[test]
fn transitive_crate_members_require_distinct_ordered_generated_outputs() {
    let file = |name: &str| {
        json!([
            "@@//pkg:lib",
            "bazel-out/cfg/bin",
            format!("bazel-out/cfg/bin/pkg/{name}"),
            false,
            false,
            false
        ])
    };
    let outputs = json!(["depset", "default", [file("lib.rlib"), file("lib.so")]]);
    let members = json!(["crate_members", "default", [["lib_2", "rlib"], ["m", "proc-macro"]]]);
    let parse = |outputs: &Value, members: &Value| {
        let mut fields: Vec<_> = FIELDS
            .iter()
            .map(|name| json!([name, ["open", "wire_limit", null, null]]))
            .collect();
        fields[4][1] = outputs.clone();
        fields[5][1] = members.clone();
        let wire = [json!([
            DIRECT_VARIANT_SECTION,
            DIRECT_VARIANT_OWNER,
            PROVIDER,
            true,
            fields
        ])];
        let rows = read_rows(&wire, &BTreeSet::from([DIRECT_VARIANT_OWNER]), true, true)?;
        let fields = rows[DIRECT_VARIANT_OWNER].as_ref().unwrap();
        Ok::<_, &'static str>(fields.iter().flat_map(all_files).count())
    };
    assert_eq!(parse(&outputs, &members), Ok(2));
    assert!(field_with_direct_variants(5, &members, true, false).is_err());
    assert!(field_with_direct_variants(1, &members, true, true).is_err());
    for invalid in [
        json!(["open", "wire_limit", null, null]),
        json!(["depset", "default", []]),
        json!(["depset", "default", [file("lib.rlib")]]),
        json!(["depset", "default", [file("lib.rlib"), file("lib.rlib")]]),
        json!(["depset", "postorder", outputs[2]]),
    ] {
        assert!(parse(&invalid, &members).is_err());
    }
    for bit in 3..=5 {
        let mut invalid = outputs.clone();
        invalid[2][0][bit] = json!(true);
        assert!(parse(&invalid, &members).is_err());
    }
    for invalid in [
        json!(["crate_members", "postorder", members[2]]),
        json!(["crate_members", "default", []]),
        json!([
            "crate_members",
            "default",
            vec![json!(["a", "rlib"]); MAX_BUILD_INFO_ROWS + 1]
        ]),
        json!(["crate_members", "default", [["", "rlib"]]]),
        json!(["crate_members", "default", [["a-b", "rlib"]]]),
        json!(["crate_members", "default", [["a", "bin"]]]),
        json!(["crate_members", "default", [["a", "rlib", "extra"]]]),
    ] {
        assert!(field_with_direct_variants(5, &invalid, true, true).is_err());
    }
}

#[test]
fn transitive_crate_members_bind_nominal_owner_kind_and_output_in_order() {
    use slug_analysis_v2::ConfigurationKey;
    use slug_build_api_v2::ActionOutput;
    use slug_build_api_v2::AnalysisDepset;
    use slug_build_api_v2::ProviderIdentity;

    let raw = json!(["crate_members", "default", [["lib", "rlib"], ["mac", "proc-macro"]]]);
    let field = field_with_direct_variants(5, &raw, true, true).unwrap();
    let Field::CrateMembers(rows) = &field else {
        panic!("crate members");
    };
    let root = crate::runtime::configured_output::test_root();
    let owner = CanonicalLabel::parse("@@//pkg:lib").unwrap();
    let key = ConfiguredTargetKey::new(owner.clone(), ConfigurationKey::from_slug(root.configuration().clone()));
    let output = |name: &str| AnalysisArtifact::Derived {
        owner: key.artifact_owner(),
        output: ActionOutput::new(root.clone(), name, ActionOutputKind::File),
    };
    let lib = output("pkg/lib.rlib");
    let mac = output("pkg/mac.so");
    let coordinate = |path| File {
        owner: "@@//pkg:lib",
        root: "bazel-out/cfg/bin",
        path,
        source: false,
        directory: false,
        symlink: false,
    };
    let files = [
        coordinate("bazel-out/cfg/bin/pkg/lib.rlib"),
        coordinate("bazel-out/cfg/bin/pkg/mac.so"),
    ];
    let mut proofs = BTreeMap::from([(&files[0], Some(lib.clone())), (&files[1], Some(mac.clone()))]);
    let info = |id: &str, schema, label: &CanonicalLabel, name: &str, kind: &str, file: &AnalysisArtifact| {
        AnalysisValue::provider(
            ProviderOccurrence::new(
                ProviderIdentity::user(ProviderId::new(PROVIDER_SOURCE, id).unwrap()),
                [
                    ("name", AnalysisValue::string(name)),
                    ("type", AnalysisValue::string(kind)),
                    ("owner", AnalysisValue::label(label.clone())),
                    ("output", AnalysisValue::artifact(file.clone())),
                ],
            )
            .with_schema_classification(schema),
        )
    };
    let a = info("CrateInfo", true, &owner, "lib", "rlib", &lib);
    let b = info("CrateInfo", true, &owner, "mac", "proc-macro", &mac);
    let deps = |order, first: &AnalysisValue, second: &AnalysisValue| {
        AnalysisValue::depset(AnalysisDepset::new(order, vec![first.clone(), second.clone()], Vec::new()).unwrap())
    };
    let actual = deps(DepsetOrder::Default, &a, &b);
    let check = |value: &AnalysisValue, mut visits, mut scratch| {
        compare_crate_members(rows, &files, Some(value), &proofs, &mut visits, &mut scratch, None)
    };
    assert_eq!(check(&actual, 4096, MAX_WIRE), [2, 0, 0]);
    assert_eq!(
        compare_field(&field, &actual, &proofs, &mut 4096, &mut 4096, 5, true),
        Verdict::Open
    );
    assert_eq!(check(&actual, 0, MAX_WIRE), [0, 0, 2]);
    assert_eq!(check(&actual, 4096, 0), [0, 0, 2]);
    assert_eq!(check(&deps(DepsetOrder::Default, &b, &a), 4096, MAX_WIRE), [0, 2, 0]);
    assert_eq!(check(&deps(DepsetOrder::Postorder, &a, &b), 4096, MAX_WIRE), [0, 2, 0]);
    let first = |value| check(&deps(DepsetOrder::Default, &value, &b), 4096, MAX_WIRE);
    assert_eq!(first(info("Foreign", true, &owner, "lib", "rlib", &lib)), [1, 0, 1]);
    assert_eq!(first(info("CrateInfo", false, &owner, "lib", "rlib", &lib)), [1, 0, 1]);
    let other = CanonicalLabel::parse("@@//pkg:other").unwrap();
    for changed in [
        info("CrateInfo", true, &other, "lib", "rlib", &lib),
        info("CrateInfo", true, &owner, "renamed", "rlib", &lib),
        info("CrateInfo", true, &owner, "lib", "proc-macro", &lib),
        info("CrateInfo", true, &owner, "lib", "rlib", &mac),
    ] {
        assert_eq!(first(changed), [1, 1, 0]);
    }
    proofs.insert(&files[0], None);
    assert_eq!(
        compare_crate_members(rows, &files, Some(&actual), &proofs, &mut 4096, &mut 4096, None),
        [1, 0, 1]
    );
}

#[test]
fn direct_alias_consumer_binds_the_selected_input_and_producer_slot() {
    use super::edges::InputRef;
    let file = |path| File {
        owner: "@@//pkg:lib",
        root: "bazel-out/cfg/bin",
        path,
        source: false,
        directory: false,
        symlink: false,
    };
    let mut rows = [
        DirectAliasRow {
            name: "foo",
            owner: "@@//pkg:lib",
            output: file("bazel-out/cfg/bin/foo.rlib"),
            metadata: Some(file("bazel-out/cfg/bin/foo.rmeta")),
            pipelining: true,
        },
        DirectAliasRow {
            name: "bar",
            owner: "@@//pkg:lib",
            output: file("bazel-out/cfg/bin/bar.rlib"),
            metadata: None,
            pipelining: false,
        },
    ];
    let mut files = BazelFiles::from_files(
        rows.iter()
            .flat_map(|row| std::iter::once(&row.output).chain(&row.metadata)),
    );
    let metadata = rows[0].metadata.as_ref().unwrap().path;
    files.record(rows[0].output.path, 4, 1, false);
    files.record(metadata, 5, 2, false);
    files.record(rows[1].output.path, 7, 0, false);
    let output = |action, output| InputRef::Produced { action, output }.pack().unwrap();
    let mut consumed = super::rustc_wrapper_pair::DirectAliasRoles::new("metadata").unwrap();
    consumed
        .record("foo", 2, output(4, 1), output(5, 2))
        .unwrap();
    consumed
        .record("bar", 0, output(7, 0), output(7, 0))
        .unwrap();
    let proof = json!({"matched": true, "direct_alias_roles": consumed.finish()});
    let expected = checksum(proof["direct_alias_roles"]["sha256"].as_str().unwrap()).unwrap();
    assert_eq!(direct_alias_roles(&rows, &files, &proof), Some(expected));
    assert_eq!(direct_alias_roles(&rows, &files, &Value::Null), None);
    let mut wrong_branch = proof.clone();
    wrong_branch["direct_alias_roles"]["branch"] = json!("objects");
    assert_eq!(direct_alias_roles(&rows, &files, &wrong_branch), None);
    rows.swap(0, 1);
    assert_eq!(direct_alias_roles(&rows, &files, &proof), None);
    rows.swap(0, 1);
    rows[0].pipelining = false;
    assert_eq!(direct_alias_roles(&rows, &files, &proof), None);
    rows[0].pipelining = true;
    let FileSlot::Unique(declaration) = files.paths.get_mut(metadata).unwrap() else {
        panic!()
    };
    declaration.slot += 1;
    assert_eq!(direct_alias_roles(&rows, &files, &proof), None);
    files.record(metadata, 5, 2, false);
    assert_eq!(direct_alias_roles(&rows, &files, &proof), None);
}
