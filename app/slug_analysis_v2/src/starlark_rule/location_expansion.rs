//! Bazel location functions over the current rule's configured Files.
use std::collections::BTreeMap;
use std::collections::HashMap;

use slug_build_api_v2::ConfiguredTargetValue;
use slug_build_api_v2::actions::spec::push_shell_escaped;
use slug_build_api_v2::depset::DepsetTraversalError;
use slug_build_api_v2::published_value::BYTE_LIMIT;
use slug_build_api_v2::published_value::NODE_LIMIT;
use slug_identity_v2::CanonicalLabel;

use super::*;

#[derive(Debug)]
pub(super) enum LocationError {
    TargetsType,
    AmbiguousTarget,
    DuplicateTarget(CanonicalLabel),
    Unterminated(&'static str),
    InvalidLabel(String),
    Undeclared(CanonicalLabel),
    NoFiles(CanonicalLabel),
    MultipleFiles(CanonicalLabel),
    WorkLimit,
    ByteLimit,
}

impl fmt::Display for LocationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TargetsType => f.write_str("ctx.expand_location targets must contain Targets"),
            Self::AmbiguousTarget => {
                f.write_str("ctx.expand_location target has ambiguous declared labels")
            }
            Self::DuplicateTarget(label) => write!(
                f,
                "Label \"{label}\" is found more than once in 'targets' list."
            ),
            Self::Unterminated(function) => write!(f, "unterminated $({function}) expression"),
            Self::InvalidLabel(error) => {
                write!(f, "invalid label in $(location) expression: {error}")
            }
            Self::Undeclared(label) => write!(
                f,
                "label '{label}' in $(location) expression is not a declared prerequisite of this rule"
            ),
            Self::NoFiles(label) => write!(
                f,
                "label '{label}' in $(location) expression expands to no files"
            ),
            Self::MultipleFiles(label) => write!(
                f,
                "label '{label}' in $(location) expression expands to more than one file, please use $(locations {label}) instead"
            ),
            Self::WorkLimit => f.write_str("ctx.expand_location work limit exceeded"),
            Self::ByteLimit => f.write_str("ctx.expand_location byte limit exceeded"),
        }
    }
}

impl std::error::Error for LocationError {}

struct Budget {
    work: usize,
    bytes: usize,
}

impl Budget {
    fn charge(&mut self, work: usize, bytes: usize) -> Result<(), LocationError> {
        self.work = self
            .work
            .checked_sub(work)
            .ok_or(LocationError::WorkLimit)?;
        self.bytes = self
            .bytes
            .checked_sub(bytes)
            .ok_or(LocationError::ByteLimit)?;
        Ok(())
    }
}

#[derive(Clone, Copy)]
enum PathKind {
    Exec,
    Root,
    Runfiles,
}

const FUNCTIONS: &[(&str, &str, PathKind, bool)] = &[
    ("location", "location ", PathKind::Exec, false),
    ("locations", "locations ", PathKind::Exec, true),
    ("execpath", "execpath ", PathKind::Exec, false),
    ("execpaths", "execpaths ", PathKind::Exec, true),
    ("rootpath", "rootpath ", PathKind::Root, false),
    ("rootpaths", "rootpaths ", PathKind::Root, true),
    ("rlocationpath", "rlocationpath ", PathKind::Runfiles, false),
    (
        "rlocationpaths",
        "rlocationpaths ",
        PathKind::Runfiles,
        true,
    ),
];

pub(super) fn expand<'v>(
    ctx: &AnalysisContext<'v>,
    input: &str,
    targets: &[Value<'v>],
) -> Result<String, LocationError> {
    let mut budget = Budget {
        work: NODE_LIMIT,
        bytes: BYTE_LIMIT,
    };
    budget.charge(targets.len(), input.len())?;
    let mut requested = HashMap::new();
    if !targets.is_empty() {
        for dependency in ctx.dependencies.iter() {
            budget.charge(1, 0)?;
            if let Some(target) = dependency.target {
                let occurrence = target.to_value().identity();
                budget.charge(1, 64)?;
                requested
                    .entry(occurrence)
                    .and_modify(|prior| {
                        if *prior != Some(&dependency.requested) {
                            *prior = None;
                        }
                    })
                    .or_insert(Some(&dependency.requested));
            }
        }
    }
    let mut explicit = BTreeMap::new();
    for &value in targets {
        let target = AnalysisConfiguredTargetValue::from_value(value)
            .ok_or(LocationError::TargetsType)?
            .retained_target();
        let label = match requested.get(&value.identity()).copied() {
            Some(Some(label)) => label,
            Some(None) => return Err(LocationError::AmbiguousTarget),
            None => target.identity().label(),
        };
        budget.charge(
            0,
            4 * std::mem::size_of::<(&CanonicalLabel, &ConfiguredTargetValue)>(),
        )?;
        if explicit.insert(label, target).is_some() {
            return Err(LocationError::DuplicateTarget(label.clone()));
        }
    }

    let mut result = String::with_capacity(input.len());
    let mut consumed = 0;
    let mut scan = 0;
    while let Some(start) = input[scan..].find("$(").map(|index| scan + index) {
        budget.charge(1, 0)?;
        scan = start + 2;
        let directive = &input[scan..];
        let Some((function, after_space, paths, plural)) =
            FUNCTIONS.iter().find_map(|&(name, prefix, kind, plural)| {
                directive
                    .strip_prefix(prefix)
                    .map(|after_space| (name, after_space, kind, plural))
            })
        else {
            continue;
        };
        let (raw, tail) = after_space
            .split_once(')')
            .ok_or(LocationError::Unterminated(function))?;
        let raw = raw.trim_matches(|c: char| (c as u32) <= 0x20);
        let label = resolve_label(ctx, raw, &mut budget)?;
        let values = collect_paths(
            ctx,
            explicit.get(&label).copied(),
            &label,
            paths,
            &mut budget,
        )?;
        if values.is_empty() {
            return Err(LocationError::NoFiles(label));
        }
        if !plural && values.len() != 1 {
            return Err(LocationError::MultipleFiles(label));
        }

        let literal = &input[consumed..start];
        reserve_output(&mut result, literal.len(), &mut budget)?;
        result.push_str(literal);
        for (index, path) in values.iter().enumerate() {
            budget.charge(1, 0)?;
            reserve_output(
                &mut result,
                path.len().saturating_mul(4).saturating_add(3),
                &mut budget,
            )?;
            if index != 0 {
                result.push(' ');
            }
            push_shell_escaped(&mut result, path);
        }
        scan = input.len() - tail.len();
        consumed = scan;
    }
    reserve_output(&mut result, input.len() - consumed, &mut budget)?;
    result.push_str(&input[consumed..]);
    Ok(result)
}

fn reserve_output(
    result: &mut String,
    additional: usize,
    budget: &mut Budget,
) -> Result<(), LocationError> {
    let needed = result
        .len()
        .checked_add(additional)
        .ok_or(LocationError::ByteLimit)?;
    if needed > result.capacity() {
        let next = needed.max(result.capacity().saturating_mul(2));
        budget.charge(0, next)?;
        result
            .try_reserve_exact(next - result.len())
            .map_err(|_| LocationError::ByteLimit)?;
    }
    Ok(())
}

fn resolve_label(
    ctx: &AnalysisContext<'_>,
    raw: &str,
    budget: &mut Budget,
) -> Result<CanonicalLabel, LocationError> {
    if raw.starts_with('@') && !raw.starts_with("@@") {
        budget.charge(ctx.location_repository_mapping.entries().len(), 0)?;
    }
    budget.charge(0, label_parse_bytes(raw, &ctx.target_label))?;
    CanonicalLabel::parse_with_package_context(raw, ctx.target_label.package(), |requested| {
        if requested.is_empty() {
            return Ok(slug_identity_v2::CanonicalRepoName::root());
        }
        let mut matches = ctx
            .location_repository_mapping
            .entries()
            .iter()
            .filter(|(apparent, _)| apparent.as_str() == requested);
        let canonical = matches.next().ok_or_else(|| {
            format!(
                "repository '@{requested}' is not visible from {}",
                ctx.target_label
            )
        })?;
        if matches.next().is_some() {
            return Err(format!(
                "repository mapping for '@{requested}' is ambiguous from {}",
                ctx.target_label
            ));
        }
        Ok(canonical.1.clone())
    })
    .map_err(LocationError::InvalidLabel)
}

fn label_parse_bytes(raw: &str, owner: &CanonicalLabel) -> usize {
    // At most three ThinArc texts are new. A label with an omitted target
    // may copy the final package segment into a separate target name.
    let owned = raw
        .len()
        .saturating_mul(2)
        .saturating_add(9 * std::mem::size_of::<usize>());
    let diagnostic = match raw.strip_prefix("@@").or_else(|| raw.strip_prefix('@')) {
        Some(spelling) => {
            let (repo, _) = spelling.split_once("//").unwrap_or((spelling, ""));
            let owner_len = owner.package().repo().as_str().len()
                + owner.package().package().as_str().len()
                + owner.target().as_str().len();
            // Repository errors can include escaped input or the owner.
            // Include formatting capacity and the fixed diagnostic text.
            repo.len()
                .saturating_mul(12)
                .saturating_add(owner_len.saturating_mul(2))
                .saturating_add(256)
        }
        None => 128,
    };
    owned.saturating_add(diagnostic)
}

fn collect_paths(
    ctx: &AnalysisContext<'_>,
    explicit: Option<&ConfiguredTargetValue>,
    label: &CanonicalLabel,
    kind: PathKind,
    budget: &mut Budget,
) -> Result<Vec<String>, LocationError> {
    let mut known = explicit.is_some();
    let mut paths = Vec::new();
    if let Some(target) = explicit {
        add_target_paths(target, kind, true, true, &mut paths, budget)?;
    }
    for dependency in ctx.dependencies.iter() {
        budget.charge(1, 0)?;
        let prefer_executable = match dependency.attribute.as_str() {
            "srcs" => false,
            "deps" | "implementation_deps" | "tools" => true,
            _ => continue,
        };
        let Some(target) = dependency
            .target
            .and_then(|value| AnalysisConfiguredTargetValue::from_value(value.to_value()))
        else {
            continue;
        };
        let target = target.retained_target();
        if &dependency.requested != label && target.identity().label() != label {
            continue;
        }
        budget.charge(ctx.resolved_attributes.len(), 0)?;
        if ctx.resolved_attributes.iter().any(|attribute| {
            attribute.kind == AttributeKind::LabelList
                && attribute.declaration_name == dependency.attribute
        }) {
            known = true;
            add_target_paths(target, kind, prefer_executable, false, &mut paths, budget)?;
        }
    }

    if declares_output(ctx, label, budget)? {
        known = true;
        add_predeclared_path(ctx, label, kind, &mut paths, budget)?;
    }
    if !known {
        return Err(LocationError::Undeclared(label.clone()));
    }

    budget.charge(
        paths
            .len()
            .saturating_mul(paths.len().max(1).ilog2() as usize + 1),
        0,
    )?;
    paths.sort_unstable_by(|left, right| left.encode_utf16().cmp(right.encode_utf16()));
    paths.dedup();
    Ok(paths)
}

fn declares_output(
    ctx: &AnalysisContext<'_>,
    label: &CanonicalLabel,
    budget: &mut Budget,
) -> Result<bool, LocationError> {
    budget.charge(
        ctx.predeclared_outputs.len() + ctx.resolved_attributes.len(),
        0,
    )?;
    if ctx
        .predeclared_outputs
        .iter()
        .any(|output| output.label == *label)
    {
        return Ok(true);
    }
    for attribute in ctx.resolved_attributes.iter() {
        match attribute.value.as_ref() {
            CoercedAttributeValue::Output(output) if output == label => return Ok(true),
            CoercedAttributeValue::OutputList(outputs) => {
                budget.charge(outputs.len(), 0)?;
                if outputs.contains(label) {
                    return Ok(true);
                }
            }
            _ => {}
        }
    }
    Ok(false)
}

fn add_target_paths(
    target: &ConfiguredTargetValue,
    kind: PathKind,
    prefer_executable: bool,
    explicit: bool,
    paths: &mut Vec<String>,
    budget: &mut Budget,
) -> Result<(), LocationError> {
    let Some(info) = target.providers().default_info() else {
        return Ok(());
    };
    let files = info.files();
    if prefer_executable
        && (!explicit || files.singleton_value().is_none())
        && let Some(executable) = info.executable()
    {
        return add_path(executable, kind, paths, budget);
    }
    if let Some(leaf) = files.singleton_value() {
        let AnalysisValueKind::Artifact(file) = leaf.kind() else {
            unreachable!("checked DefaultInfo files contain only artifacts")
        };
        return add_path(file, kind, paths, budget);
    }
    let values = files
        .to_list_charged(|work, bytes| budget.charge(work, bytes))
        .map_err(|error| match error {
            DepsetTraversalError::Operation(error) => error,
            _ => LocationError::ByteLimit,
        })?;
    for value in values {
        let AnalysisValueKind::Artifact(file) = value.kind() else {
            unreachable!("checked DefaultInfo files contain only artifacts")
        };
        add_path(file, kind, paths, budget)?;
    }
    Ok(())
}

fn add_path(
    file: &AnalysisArtifact,
    kind: PathKind,
    paths: &mut Vec<String>,
    budget: &mut Budget,
) -> Result<(), LocationError> {
    let parts = match kind {
        PathKind::Exec => file.path_parts(),
        PathKind::Root | PathKind::Runfiles => file.short_path_parts(),
    };
    add_path_parts(parts.as_slice(), kind, paths, budget)
}

fn add_predeclared_path(
    ctx: &AnalysisContext<'_>,
    label: &CanonicalLabel,
    kind: PathKind,
    paths: &mut Vec<String>,
    budget: &mut Budget,
) -> Result<(), LocationError> {
    let repo = ctx.retained_owner.label().package().repo();
    let package = ctx.package_path.as_str();
    let sep = if package.is_empty() { "" } else { "/" };
    let target = label.target().as_str();
    let root = ctx.output_root.path();
    // Match the repository-relative path of a predeclared output without
    // creating an ActionOutput solely to display its path.
    match (kind, repo.is_root()) {
        (PathKind::Exec, true) => {
            add_path_parts(&[root, "/", package, sep, target], kind, paths, budget)
        }
        (PathKind::Exec, false) => add_path_parts(
            &[root, "/external/", repo.as_str(), "/", package, sep, target],
            kind,
            paths,
            budget,
        ),
        (_, true) => add_path_parts(&[package, sep, target], kind, paths, budget),
        (_, false) => add_path_parts(
            &["../", repo.as_str(), "/", package, sep, target],
            kind,
            paths,
            budget,
        ),
    }
}

fn add_path_parts(
    mut parts: &[&str],
    kind: PathKind,
    paths: &mut Vec<String>,
    budget: &mut Budget,
) -> Result<(), LocationError> {
    let prefix = if matches!(kind, PathKind::Runfiles) {
        if let Some(external) = parts.strip_prefix(&["../"]) {
            parts = external;
            ""
        } else {
            "_main/"
        }
    } else if parts.iter().any(|part| part.contains('/')) {
        ""
    } else {
        "./"
    };
    let len = prefix.len() + parts.iter().map(|part| part.len()).sum::<usize>();
    budget.charge(1, len.saturating_add(4 * std::mem::size_of::<String>()))?;
    let mut path = String::with_capacity(len);
    path.push_str(prefix);
    for part in parts {
        path.push_str(part);
    }
    paths.push(path);
    Ok(())
}
