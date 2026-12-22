//! Exact process-wrapper File operands from one admitted Aquery render.

use std::ops::Range;

use sha2::{Digest, Sha256};

use slug_analysis_v2::ConfiguredAction;
use slug_build_api_v2::{
    ActionOutput, ActionOutputKind, AnalysisArtifact, AnalysisValueKind, RetainedArgCall, RetainedArgsInputs, RetainedCommandLineSegment,
    RetainedScalarValue, RetainedSpawnInvocation, RetainedVectorSource, SpawnExecutable,
};
use slug_build_api_v2::actions::{ForcedMultilineParamCommitment, ObservedSpawnArguments};

use super::rustc_contributors::{InputRoles, select_wrapper_arg_files};
use slug_build_api_v2::ProviderCollection;
use slug_identity_v2::CanonicalLabel;
use slug_query_v2::receipt::GraphReceiptError;
use slug_query_v2::receipt::GraphReceiptLimit;

use super::rustc_extern::matches_direct;
use super::rustc_sysroot::SysrootDonor;
use super::{
    MAX_PATH_BYTES, Producers, RustcLogicalCalls, RustcObservedCallRanges, RustcObservedCalls,
    RustcRenderedCalls, RustcSourceCrateRoot, pinned_rustc_source_crate_root, rustc_source_root_word,
};

pub(in crate::runtime) const MAX_FILES: usize = 32;
pub(in crate::runtime) const MAX_WORDS: usize = 4096;
pub(in crate::runtime) const MAX_ENV_FILES: usize = 64;
pub(in crate::runtime) const MAX_TREE_ROLES: usize = 64;
pub(in crate::runtime) const MAX_STDLIB_FILES: usize = super::rust_dirname_owner::MAX_SLOTS;
pub(in crate::runtime) const MAX_LOGICAL_SIDECAR: usize = (8 << 10) + 64 * MAX_WORDS;
const LOGICAL_WORD_BYTES: usize = 4 << 20;
const LOGICAL: &str = "rustc_logical_word_bound";

/// Exact unspilled logical strings from the already-observed action render.
/// Word hashes are independent of host path normalization and retain order.
pub(in crate::runtime) struct LogicalWords {
    pub(in crate::runtime) raw_sha256: [u8; 32],
    pub(in crate::runtime) hashes: Vec<[u8; 32]>,
    pub(in crate::runtime) primary_roles: Vec<(u16, &'static str)>,
    pub(in crate::runtime) grammar: Option<Vec<u8>>,
}

impl LogicalWords {
    pub(in crate::runtime) fn capture(
        argv: &[String],
        primary_roles: Vec<(u16, &'static str)>,
    ) -> Result<Self, &'static str> {
        let (_, words) = Self::summarize(argv, true, true, |_, _| {})?;
        let mut words = words.ok_or(LOGICAL)?;
        words.primary_roles = primary_roles;
        Ok(words)
    }

    /// Validate and frame the render once for both the literal and ordered
    /// comparisons. Failure to reserve optional word hashes must leave the
    /// independent raw and literal summaries available.
    pub(in crate::runtime) fn summarize(
        argv: &[String],
        ordered: bool,
        capture_grammar: bool,
        mut visit: impl FnMut(usize, &str),
    ) -> Result<([u8; 32], Option<Self>), &'static str> {
        if argv.is_empty() || argv.len() > MAX_WORDS {
            return Err(LOGICAL);
        }
        let mut hashes = Vec::new();
        let ordered = ordered && hashes.try_reserve_exact(argv.len()).is_ok();
        let mut grammar = Vec::new();
        let mut grammar =
            (ordered && capture_grammar && grammar.try_reserve_exact(argv.len()).is_ok())
                .then_some(grammar);
        let mut position = 0;
        let raw_sha256 = Self::digest(argv, |word| {
            visit(position, word);
            if ordered {
                hashes.push(Sha256::digest(word.as_bytes()).into());
            }
            if let Some(grammar) = grammar.as_mut() {
                grammar.push(rendered_grammar_code(argv, position, word));
            }
            position += 1;
        })?;
        let words = ordered.then_some(Self {
            raw_sha256,
            hashes,
            primary_roles: Vec::new(),
            grammar,
        });
        Ok((raw_sha256, words))
    }

    pub(super) fn digest(argv: &[String], mut visit: impl FnMut(&str)) -> Result<[u8; 32], &'static str> {
        if argv.is_empty() || argv.len() > MAX_WORDS {
            return Err(LOGICAL);
        }
        let mut raw = Sha256::new();
        raw.update(b"slug.stage103.logical-argv\0v1");
        let mut bytes = 0usize;
        for word in argv {
            bytes = bytes.checked_add(word.len()).and_then(|n| n.checked_add(4))
                .filter(|&n| n <= LOGICAL_WORD_BYTES).ok_or(LOGICAL)?;
            if word.contains('\0') {
                return Err(LOGICAL);
            }
            raw.update((word.len() as u32).to_be_bytes());
            raw.update(word.as_bytes());
            visit(word);
        }
        Ok(raw.finalize().into())
    }
}

fn rendered_grammar_code(argv: &[String], position: usize, word: &str) -> u8 {
    if position > 0 && argv[position - 1] == "-L" && word.contains('/') && !word.starts_with('-') {
        16
    } else {
        word_grammar(word)
    }
}

pub(in crate::runtime) fn rendered_word_grammar(argv: &[String], position: usize) -> &'static str {
    argv.get(position).map_or("unavailable", |word| {
        word_grammar_name(rendered_grammar_code(argv, position, word))
    })
}

// Grammar categories are diagnostic only. No value, suffix or path text
// leaves the accepted render, and no category grants an artifact identity.
fn word_grammar(word: &str) -> u8 {
    for (index, prefix) in ["--emit=", "--codegen=metadata=", "--codegen=extra-filename=", "--codegen=linker=",
        "--codegen=link-arg=", "--codegen=", "--remap-path-prefix=", "--extern=", "-Ldependency=",
        "-Lnative=", "--out-dir=", "--sysroot=", "--cfg="] .into_iter().enumerate() {
        if word.starts_with(prefix) { return (index + 1) as u8; }
    }
    if word.starts_with('-') { 14 } else if word.contains('/') { 15 } else { 0 }
}

pub(in crate::runtime) fn word_grammar_name(code: u8) -> &'static str {
    ["literal", "emit", "codegen_metadata", "codegen_extra_filename", "codegen_linker", "codegen_link_arg",
     "codegen", "remap_path", "extern", "dependency_search", "native_search", "out_dir", "sysroot", "cfg",
     "other_option", "path_word", "search_path_operand", "stdlib_dirname_call"].get(usize::from(code)).copied().unwrap_or("unavailable")
}

// The call coordinate came from the pinned provider/mapper registration.
// This only names its actual ordinary rendered range; it conveys no new
// per-File path equivalence or normalized word credit.
fn mark_stdlib_operand_grammar(grammar:&mut [u8], argv:&[String], ends:&[usize], segment:usize, range:Range<usize>) {
    if grammar.len()!=argv.len() || range.is_empty() || range.len()%2!=0
        || !ends.get(segment).zip(segment.checked_add(1).and_then(|next|ends.get(next))).is_some_and(|(&start,&end)| start<=range.start && range.end<=end)
        || !argv.get(range.clone()).is_some_and(|words| words.chunks_exact(2).all(|pair|pair[0]=="-L" && !pair[1].is_empty()))
    { return; }
    for position in (range.start+1..range.end).step_by(2) { grammar[position]=17; }
}

#[cfg(test)]
pub(in crate::runtime) fn check_logical_stdlib_grammar_names_only_exact_observed_call_range() {
    super::rust_dirname_owner::check_stdlib_member_groups();
    let argv=["-L","other/path","-L","stdlib/path","-L","foreign/path"].map(str::to_owned);
    let full = LogicalWords::capture(&argv, Vec::new()).unwrap();
    let (raw, lazy) = LogicalWords::summarize(&argv, true, false, |_, _| {}).unwrap();
    let lazy = lazy.unwrap();
    assert_eq!((raw, &lazy.hashes), (full.raw_sha256, &full.hashes));
    assert!(lazy.grammar.is_none());
    let mut grammar = full.grammar.unwrap();
    for (at, &code) in grammar.iter().enumerate() {
        assert_eq!(rendered_word_grammar(&argv, at), word_grammar_name(code));
    }
    assert_eq!(rendered_word_grammar(&argv, argv.len()), "unavailable");
    assert_eq!(rendered_word_grammar(&argv, usize::MAX), "unavailable");
    assert_eq!(word_grammar_name(grammar[3]),"search_path_operand");
    let old=grammar.clone();
    mark_stdlib_operand_grammar(&mut grammar,&argv,&[0,2,4,6],1,2..6);
    assert_eq!(grammar,old);
    mark_stdlib_operand_grammar(&mut grammar,&argv,&[0,2,4,6],1,2..4);
    assert_eq!(word_grammar_name(grammar[3]),"stdlib_dirname_call");
    assert_eq!(word_grammar_name(grammar[5]),"search_path_operand");
}

pub(in crate::runtime) fn primary_role_name(name: &str) -> Option<&'static str> {
    match name {
        "wrapper_output" => Some("wrapper_output"),
        "emit_link" => Some("emit_link"),
        "emit_metadata" => Some("emit_metadata"),
        "emit_dep_info" => Some("emit_dep_info"),
        "primary_out_dir" => Some("primary_out_dir"),
        "primary_bin_remap" => Some("primary_bin_remap"),
        _ => None,
    }
}

pub(super) fn primary_output_words(
    action: &ConfiguredAction, observed: &ObservedSpawnArguments<'_>, primary: &ActionOutput,
) -> Result<Vec<(u16, &'static str)>, &'static str> {
    family_primary_output_words(action, observed, primary, false)
}

fn primary_output_delimiter(argv: &[String], ends: &[usize], bootstrap: bool) -> Result<usize, &'static str> {
    let end = match (bootstrap, ends) {
        // Only after the family's typed bootstrap compiler proof. The empty
        // wrapper region 1..1 cannot supply a wrapper_output role.
        (true, [1, 3, last]) if *last == argv.len() && *last > 3 => 1,
        (false, [1, end, ..]) => *end,
        _ => return Err(LOGICAL),
    };
    (argv.get(end).map(String::as_str) == Some("--")).then_some(end).ok_or(LOGICAL)
}

#[test]
fn bootstrap_primary_region_never_substitutes_for_the_wrapped_launch() {
    let argv = ["script", "--", "rustc", "root.rs", "--emit=link=bin"].map(str::to_owned);
    assert_eq!(primary_output_delimiter(&argv, &[1, 3, 5], true), Ok(1));
    assert_eq!(primary_output_delimiter(&argv, &[1, 3, 5], false), Err(LOGICAL));
    assert_eq!(primary_output_delimiter(&argv, &[1, 1, 3, 5], false), Ok(1));
    for ends in [&[1, 1, 3, 5][..], &[1, 2, 5], &[1, 3, 4]] {
        assert_eq!(primary_output_delimiter(&argv, ends, true), Err(LOGICAL));
    }
}

pub(super) fn family_primary_output_words(
    action: &ConfiguredAction, observed: &ObservedSpawnArguments<'_>, primary: &ActionOutput,
    bootstrap: bool,
) -> Result<Vec<(u16, &'static str)>, &'static str> {
    let spawn = action.spawn_spec().ok_or(LOGICAL)?;
    let owner = action.context().owner().artifact_owner();
    let argv = observed.argv();
    let end = primary_output_delimiter(argv, observed.segment_ends(), bootstrap)?;
    let mut words = Vec::new();
    let mut work = MAX_WORDS;
    let mut mapper_work = 2 * super::rustc_mapper::MAX_MAPPER_SOURCE_ROWS;
    for segment in spawn.command_line().segments() {
        work = work.checked_sub(1).ok_or(LOGICAL)?;
        let RetainedCommandLineSegment::ArgsSnapshot(args) = segment else { continue };
        for call in args.recipe().calls() {
            work = work.checked_sub(1).ok_or(LOGICAL)?;
            if let RetainedArgCall::AddAll(vector) = call {
                use super::rustc_mapper::{MAX_MAPPER_SOURCE_ROWS, PinnedFileMapper, pinned_file_mapper};
                let options = vector.options();
                if options.arg_name.is_some() || options.before_each.is_some()
                    || options.join_with.is_some() || options.format_joined.is_some()
                    || options.terminate_with.is_some() || options.uniquify || !options.omit_if_empty
                { continue; }
                let RetainedVectorSource::Mapped { inputs: RetainedArgsInputs::Sequence(values), mapper, .. } = vector.source() else { continue };
                let [value] = values.as_ref() else { continue };
                let AnalysisValueKind::Artifact(AnalysisArtifact::Derived { owner: file_owner, output }) = value.kind() else { continue };
                if file_owner != &owner || !output.shares_backing_with(primary) { continue; }
                let (role, expected_mapper) = match options.format_each.as_deref() {
                    Some("--out-dir=%s") if !options.expand_directories => ("primary_out_dir", PinnedFileMapper::OutDir),
                    Some("--remap-path-prefix=%s/=") => ("primary_bin_remap", PinnedFileMapper::BinDir),
                    _ => continue,
                };
                let Some(remaining) = mapper_work.checked_sub(MAX_MAPPER_SOURCE_ROWS) else { continue };
                mapper_work = remaining;
                if pinned_file_mapper(mapper.published_callable()) != Some(expected_mapper) { continue; }
                let path = primary.path();
                if path.len() > MAX_PATH_BYTES { continue; }
                let expected = match role {
                    "primary_out_dir" => format!("--out-dir={}", path.rsplit_once('/').ok_or(LOGICAL)?.0),
                    _ => {
                        let mut components = path.splitn(4, '/');
                        let (Some("bazel-out"), Some(config), Some("bin"), Some(_)) = (components.next(), components.next(), components.next(), components.next()) else { continue };
                        format!("--remap-path-prefix=bazel-out/{config}/bin/=")
                    }
                };
                let mut positions = (end + 2..argv.len()).filter(|&position| argv[position] == expected);
                let Some(position) = positions.next().filter(|_| positions.next().is_none()) else { continue };
                if words.iter().any(|row: &(u16, &'static str)| row.0 == position as u16 || row.1 == role) { return Err(LOGICAL); }
                words.push((u16::try_from(position).map_err(|_| LOGICAL)?, role));
                continue;
            }
            let RetainedArgCall::Scalar(scalar) = call else { continue };
            let (name, value, format) = scalar.authored_parts();
            let RetainedScalarValue::Artifact(AnalysisArtifact::Derived { owner: file_owner, output }) = value else { continue };
            if file_owner != &owner || output != primary || output.kind() != ActionOutputKind::File {
                continue;
            }
            let (role, prefix) = match (name, format) {
                (Some("--output-file"), None) => ("wrapper_output", None),
                (None, Some("--emit=link=%s")) => ("emit_link", Some("--emit=link=")),
                (None, Some("--emit=metadata=%s")) => ("emit_metadata", Some("--emit=metadata=")),
                (None, Some("--emit=dep-info=%s")) => ("emit_dep_info", Some("--emit=dep-info=")),
                _ => continue,
            };
            // A typed scalar emits one exact word (and optional name). A
            // unique matching occurrence identifies its actual position;
            // authored lookalike repeats make this proof unavailable.
            let region = if prefix.is_some() { end + 2..argv.len() } else { 1..end };
            let mut positions = region.filter(|&position| {
                if let Some(prefix) = prefix {
                    argv[position].strip_prefix(prefix) == Some(primary.path())
                } else {
                    position > 1 && argv[position - 1] == "--output-file" && argv[position] == primary.path()
                }
            });
            let position = positions.next().filter(|_| positions.next().is_none()).ok_or(LOGICAL)?;
            if words.iter().any(|row: &(u16, &'static str)| row.0 == position as u16 || row.1 == role) {
                return Err(LOGICAL);
            }
            words.push((u16::try_from(position).map_err(|_| LOGICAL)?, role));
        }
    }
    words.sort_unstable_by_key(|row| row.0);
    Ok(words)
}
// Pinned rustc.bzl emits each build_env_file with scalar Args.add. Join
// the whole ordered group, including repeated Files, to the ordinary render.
fn env_file_words<'a>(
    action: &ConfiguredAction, observed: &ObservedSpawnArguments<'_>, producers: &Producers<'a>,
    mut require: impl FnMut([u16; 2], &AnalysisArtifact) -> Result<(), &'static str>,
) -> Result<Vec<(u16, ArtifactSlot<'a>)>, &'static str> {
    let spawn = action.spawn_spec().ok_or(LOGICAL)?;
    let Some(RetainedCommandLineSegment::ArgsSnapshot(snapshot)) = spawn.command_line().segments().first() else { return Err(LOGICAL) };
    let calls = snapshot.recipe().calls();
    let argv = observed.argv();
    let [1, end, ..] = observed.segment_ends() else { return Err(LOGICAL) };
    if *end >= argv.len() || argv.len() > MAX_WORDS || (*end - 1) % 2 != 0
        || argv[*end] != "--" || calls.len() > MAX_WORDS { return Err(LOGICAL); }
    let mut positions = (1..*end).step_by(2).filter(|&position| argv[position] == "--env-file");
    let mut result = Vec::new();
    let mut seen = 0;
    for call in calls {
        let RetainedArgCall::Scalar(scalar) = call else { continue };
        let (name, value, format) = scalar.authored_parts();
        if name != Some("--env-file") { continue; }
        let RetainedScalarValue::Artifact(file) = value else { return Err(LOGICAL) };
        if format.is_some() || seen == MAX_ENV_FILES { return Err(LOGICAL); }
        seen += 1;
        let position = positions.next().ok_or(LOGICAL)? + 1;
        let AnalysisArtifact::Derived { output, .. } = file else {
            // Source Files retain their exact raw words. They do not gain a
            // generated producer role or interrupt the generated sequence.
            if matches!(file, AnalysisArtifact::Source(_)) && argv[position].as_str() == file.path().as_ref() { continue; }
            return Err(LOGICAL);
        };
        let (artifact, coordinate) = ArtifactSlot::resolve(producers, file)?;
        if !artifact.output.shares_backing_with(output) || argv[position] != artifact.output.path() { return Err(LOGICAL); }
        require(coordinate, file)?;
        result.try_reserve_exact(1).map_err(|_| LOGICAL)?;
        result.push((u16::try_from(position).map_err(|_| LOGICAL)?, artifact));
    }
    if positions.next().is_some() { return Err(LOGICAL); }
    Ok(result)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::runtime) enum TreeRole { OutDir, SubstDir }

impl TreeRole {
    pub(in crate::runtime) fn from_name(name: &str) -> Option<Self> {
        match name { "out_dir" => Some(Self::OutDir), "subst_dir" => Some(Self::SubstDir), _ => None }
    }
    pub(in crate::runtime) fn name(self) -> &'static str {
        match self { Self::OutDir => "out_dir", Self::SubstDir => "subst_dir" }
    }
    pub(in crate::runtime) fn flag(self) -> &'static str {
        match self { Self::OutDir => "--out-dir", Self::SubstDir => "--subst" }
    }
    pub(in crate::runtime) fn word_hash(self, path: &str) -> [u8; 32] {
        let mut hash = Sha256::new();
        hash.update(path.as_bytes());
        if self == Self::SubstDir { hash.update(b"="); hash.update(path.as_bytes()); }
        hash.finalize().into()
    }
    fn matches(self, path: &str, word: &str) -> bool {
        match self { Self::OutDir => word == path, Self::SubstDir => word.split_once('=') == Some((path, path)) }
    }
}

// These two flags have separate roles from rustc's inline --out-dir=.
// Preserve the full ordered group of each and accept only a singleton native
// Directory argument, with the substitution key exactly its unmapped path.
fn tree_word_group<'a>(
    calls: &[RetainedArgCall],
    argv: &[String],
    end: usize,
    role: TreeRole,
    manifest: Option<usize>,
    producers: &Producers<'a>,
    require: &mut impl FnMut(&AnalysisArtifact) -> Result<(), &'static str>,
) -> Result<Vec<(u16, TreeRole, ArtifactSlot<'a>)>, &'static str> {
    let mut positions = (1..end).step_by(2).filter(|&position| argv[position] == role.flag());
    let mut rows = Vec::new();
    for (index, call) in calls.iter().enumerate() {
        // Only the independently selected primary dirname call can consume
        // the extra --subst pair. It is not a transitive directory File.
        if manifest == Some(index) {
            if role != TreeRole::SubstDir || positions.next() != Some(CLI_MANIFEST - 1) {
                return Err(LOGICAL);
            }
            continue;
        }
        match call {
            RetainedArgCall::Scalar(scalar) => {
                let (name, value, format) = scalar.authored_parts();
                if name != Some(role.flag()) { continue; }
                if role != TreeRole::SubstDir || format.is_some() { return Err(LOGICAL); }
                let RetainedScalarValue::String(value) = value else { return Err(LOGICAL) };
                let position = positions.next().ok_or(LOGICAL)? + 1;
                if argv[position] != value.as_str() { return Err(LOGICAL); }
            }
            RetainedArgCall::AddAll(vector) => {
                let options = vector.options();
                if options.before_each.as_deref() != Some(role.flag()) { continue; }
                if options.arg_name.is_some() || options.join_with.is_some() || options.format_joined.is_some()
                    || options.terminate_with.is_some() || options.uniquify || !options.omit_if_empty || options.expand_directories
                { return Err(LOGICAL); }
                let RetainedVectorSource::Sequence(values) = vector.source() else { return Err(LOGICAL) };
                let [RetainedScalarValue::Artifact(file @ AnalysisArtifact::Derived { owner, output })] = values.as_ref() else { return Err(LOGICAL) };
                if output.kind() != ActionOutputKind::Directory || output.path().len() > MAX_PATH_BYTES { return Err(LOGICAL); }
                let path = output.path();
                match role {
                    TreeRole::OutDir if options.format_each.is_none() => {}
                    TreeRole::SubstDir if !path.contains('%') && !path.contains('=')
                        && options.format_each.as_deref().and_then(|format| format.strip_suffix("=%s")) == Some(path) => {}
                    _ => return Err(LOGICAL),
                }
                let declaration = producers.get(&(owner.clone(), output)).ok_or(LOGICAL)?;
                let declared = declaration.declaration.outputs().get(declaration.slot as usize).ok_or(LOGICAL)?;
                if !declared.shares_backing_with(output) || declared.kind() != ActionOutputKind::Directory { return Err(LOGICAL); }
                let position = positions.next().ok_or(LOGICAL)? + 1;
                if !role.matches(path, &argv[position]) || rows.len() == MAX_TREE_ROLES { return Err(LOGICAL); }
                require(file)?;
                // The broad Slug graph independently proves actual declared
                // input membership before translating this typed coordinate.
                let artifact = ArtifactSlot { producer: declaration.ordinal as usize, output: declared };
                rows.try_reserve_exact(1).map_err(|_| LOGICAL)?;
                rows.push((u16::try_from(position).map_err(|_| LOGICAL)?, role, artifact));
            }
            RetainedArgCall::AddJoined(_) => continue,
        }
    }
    if positions.next().is_some() { return Err(LOGICAL); }
    Ok(rows)
}

fn tree_words<'a>(action: &ConfiguredAction, observed: &ObservedSpawnArguments<'_>, producers: &Producers<'a>, mut require: impl FnMut(&AnalysisArtifact) -> Result<(), &'static str>) -> Vec<(u16, TreeRole, ArtifactSlot<'a>)> {
    let Some(spawn) = action.spawn_spec() else { return Vec::new() };
    let Some(RetainedCommandLineSegment::ArgsSnapshot(snapshot)) = spawn.command_line().segments().first() else { return Vec::new() };
    let argv = observed.argv();
    let [1, end, ..] = observed.segment_ends() else { return Vec::new() };
    let calls = snapshot.recipe().calls();
    if *end >= argv.len() || argv.len() > MAX_WORDS || (*end - 1) % 2 != 0
        || argv[*end] != "--" || calls.len() > MAX_WORDS { return Vec::new(); }
    let mut result = Vec::new();
    for role in [TreeRole::OutDir, TreeRole::SubstDir] {
        if let Ok(rows) = tree_word_group(calls, argv, *end, role, None, producers, &mut require) {
            if result.len() + rows.len() > MAX_TREE_ROLES || result.try_reserve_exact(rows.len()).is_err() { return Vec::new(); }
            result.extend(rows);
        }
    }
    result.sort_unstable_by_key(|row| row.0);
    result
}

const SCOPE: &str = "rustc_wrapper_selected_action";
const ROLE: &str = "rustc_wrapper_regular_file_role";
const RANGE: &str = "rustc_wrapper_argv_range";

#[derive(Clone, Copy)]
pub(in crate::runtime) struct Request<'a> {
    pub(super) action: &'a ConfiguredAction,
    pub(super) ordinal: usize,
    call: [usize; 2],
    source: Option<Result<RustcSourceCrateRoot<'a>, &'static str>>,
    logical_words: bool,
}

impl<'a> Request<'a> {
    pub(in crate::runtime) fn new(
        action: &'a ConfiguredAction,
        ordinal: usize,
        path_roles: Option<&'a ProviderCollection>,
    ) -> Result<Self, &'static str> {
        let spawn = action.spawn_spec().ok_or(SCOPE)?;
        let (call, _, _) = select_wrapper_arg_files(spawn.command_line()).map_err(|_| ROLE)?;
        let source = path_roles.map(|providers| {
            pinned_rustc_source_crate_root(spawn, providers).ok_or("rustc_wrapper_source_registration")
        });
        Ok(Self { action, ordinal, call: [0, call as usize], source, logical_words: false })
    }

    pub(in crate::runtime) fn with_logical_words(mut self, requested: bool) -> Self {
        self.logical_words = requested;
        self
    }

    pub(super) fn source_label(self) -> Option<&'a CanonicalLabel> {
        self.source.and_then(Result::ok).map(|source| source.label)
    }
}

pub(in crate::runtime) struct ArtifactSlot<'a> {
    pub(in crate::runtime) producer: usize,
    pub(in crate::runtime) output: &'a ActionOutput,
}

impl<'a> ArtifactSlot<'a> {
    pub(super) fn resolve(producers: &Producers<'a>, file: &AnalysisArtifact) -> Result<(Self, [u16; 2]), &'static str> {
        let AnalysisArtifact::Derived { owner, output } = file else { return Err(ROLE) };
        let producer = producers.get(&(owner.clone(), output)).ok_or(ROLE)?;
        let declared = producer.declaration.outputs().get(producer.slot as usize).ok_or(ROLE)?;
        if declared != output || declared.kind() != ActionOutputKind::File
            || declared.path().len() > MAX_PATH_BYTES
        {
            return Err(ROLE);
        }
        let action = u16::try_from(producer.ordinal).map_err(|_| ROLE)?;
        let slot = u16::try_from(producer.slot).map_err(|_| ROLE)?;
        Ok((Self { producer: usize::from(action), output: declared }, [action, slot]))
    }
}

/// The actual forced parameter frame from the same selected role render.
pub(in crate::runtime) struct ParameterExecutionLink {
    pub(in crate::runtime) configuration: String,
    pub(in crate::runtime) parameter: ForcedMultilineParamCommitment,
}

pub(in crate::runtime) struct PathRoles<'a> {
    pub(in crate::runtime) source: &'a CanonicalLabel,
    pub(in crate::runtime) source_position: u16,
    pub(in crate::runtime) donor: ArtifactSlot<'a>,
    pub(in crate::runtime) donor_position: u16,
    pub(in crate::runtime) donor_digest: [u8; 32],
    pub(in crate::runtime) compiler: Option<(u16, ArtifactSlot<'a>)>,
    pub(in crate::runtime) parameter_link: Option<ParameterExecutionLink>,
}

pub(in crate::runtime) struct StdlibSearchMember<'a> {
    pub(in crate::runtime) group: u16,
    pub(in crate::runtime) file: ArtifactSlot<'a>,
}

pub(in crate::runtime) struct StdlibSearchObservation<'a> {
    pub(in crate::runtime) range: [usize;2],
    pub(in crate::runtime) members: Vec<StdlibSearchMember<'a>>,
    pub(in crate::runtime) digest: [u8;32],
}

pub(in crate::runtime) struct Observation<'a> {
    pub(in crate::runtime) declarations: [u8; 32],
    pub(in crate::runtime) primary: ArtifactSlot<'a>,
    pub(in crate::runtime) wrapper: ArtifactSlot<'a>,
    pub(in crate::runtime) files: Vec<ArtifactSlot<'a>>,
    pub(in crate::runtime) range: Range<usize>,
    pub(in crate::runtime) paths: Option<Result<PathRoles<'a>, &'static str>>,
    pub(in crate::runtime) logical_words: Option<Result<LogicalWords, &'static str>>,
    pub(in crate::runtime) env_files: Vec<(u16, ArtifactSlot<'a>)>,
    pub(in crate::runtime) tree_roles: Vec<(u16, TreeRole, ArtifactSlot<'a>)>,
    pub(in crate::runtime) stdlib_search: Option<Result<StdlibSearchObservation<'a>, &'static str>>,
}

pub(in crate::runtime) struct Probe<'a> {
    request: Request<'a>,
    declarations: [u8; 32],
    calls: RustcObservedCalls,
    donor: Result<Option<SysrootDonor<'a>>, &'static str>,
    stdlib_call: Option<[usize; 2]>,
    stdlib_file_roles: Option<super::PreparedRustcFileRoles<'a>>,
    roles: Result<InputRoles, &'static str>,
    source: Result<(), &'static str>,
    files: Result<Vec<ArtifactSlot<'a>>, &'static str>,
    observation: Option<Result<Observation<'a>, &'static str>>,
}

impl<'a> Probe<'a> {
    pub(super) fn new(
        request: Request<'a>, declarations: [u8; 32], roles: Result<InputRoles, &'static str>,
        source: Result<(), &'static str>,
    ) -> Self {
        let mut files = Vec::new();
        let files = files.try_reserve_exact(MAX_FILES)
            .map(|()| files).map_err(|_| "rustc_wrapper_operand_storage");
        let mut calls = RustcObservedCalls::new(request.call);
        let donor = request.source.and_then(Result::ok).map(|source| {
            let donor = SysrootDonor::admit(request.action)?;
            // The wrapper File visitor is attached to sorted slot zero.
            if source.call[0] == 0 || donor.call[0] == 0 {
                return Err(RANGE);
            }
            let mut selected = calls;
            selected.insert(source.call)?;
            selected.insert(donor.call)?;
            calls = selected;
            Ok(donor)
        }).transpose();
        let mut stdlib_file_roles = None;
        let stdlib_call = (request.logical_words && request.source.is_some()).then(|| {
            let view = slug_analysis_v2::ConfiguredSpawnActionView::from_configured_action(request.action).ok()?;
            let owner = request.action.context().owner().artifact_owner();
            let mut work = super::RUSTC_FILE_ROLE_VISITS;
            let role = super::rust_dirname_owner::admit(&view, &owner, &mut work).ok()?;
            let (call, out_dir) = role.range_coordinates();
            // The wrapper File visitor stays attached to sorted slot zero.
            if call[0] == 0 { return None; }
            calls.insert(call).ok()?;
            if let Some(out_dir)=out_dir.filter(|call|call[0]!=0) {
                let mut selected=calls;
                if selected.insert(out_dir).is_ok() {
                    calls=selected;
                    stdlib_file_roles=Some(super::PreparedRustcFileRoles {owner:role,stdlib:call,out_dir,work_left:work});
                }
            }
            Some(call)
        }).flatten();
        Self { request, declarations, calls, donor, stdlib_call, stdlib_file_roles, roles, source, files, observation: None }
    }

    pub(in crate::runtime) fn coordinates(&self, action: &ConfiguredAction) -> Option<RustcObservedCalls> {
        std::ptr::eq(self.request.action, action).then_some(self.calls)
    }

    pub(super) fn visit(&mut self, file: &AnalysisArtifact, producers: &Producers<'a>) {
        if let Ok(files) = &mut self.files {
            let result = (|| {
                let roles = self.roles.as_mut().map_err(|reason| *reason)?;
                if files.len() == MAX_FILES {
                    return Err("rustc_wrapper_operand_count");
                }
                let (file, raw) = ArtifactSlot::resolve(producers, file)?;
                roles.require(raw)?;
                files.push(file);
                Ok(())
            })();
            if let Err(reason) = result {
                self.files = Err(reason);
            }
        }
    }

    pub(super) fn capture(
        &mut self, action: &ConfiguredAction, ordinal: u32, producers: &Producers<'a>,
        observed: Option<&ObservedSpawnArguments<'_>>, ranges: RustcObservedCallRanges,
    ) {
        if self.observation.is_some() {
            self.observation = Some(Err(SCOPE));
            return;
        }
        self.observation = Some((|| {
            if self.coordinates(action).is_none() || ordinal as usize != self.request.ordinal {
                return Err(SCOPE);
            }
            let spawn = action.spawn_spec().ok_or(SCOPE)?;
            let primary = action.outputs().first().ok_or(SCOPE)?;
            let declaration = producers.get(&(action.context().owner().artifact_owner(), primary)).ok_or(SCOPE)?;
            if !std::ptr::eq(declaration.declaration, action)
                || declaration.ordinal != ordinal || declaration.slot != 0 || primary.kind() != ActionOutputKind::File
            {
                return Err(SCOPE);
            }
            let primary = ArtifactSlot { producer: ordinal as usize, output: declaration.declaration.outputs().first().ok_or(SCOPE)? };
            let executable = match spawn.invocation() {
                RetainedSpawnInvocation::Executable(SpawnExecutable::Artifact(file)) => file,
                RetainedSpawnInvocation::Executable(SpawnExecutable::FilesToRun(run)) => run.executable().ok_or(ROLE)?,
                _ => return Err(ROLE),
            };
            let (wrapper, _) = ArtifactSlot::resolve(producers, executable)?;
            let observed = observed.filter(|row| row.execution_directories_for(spawn)).ok_or(RANGE)?;
            if observed.argv().first().map(String::as_str) != Some(wrapper.output.path()) {
                return Err(RANGE);
            }
            let files = std::mem::replace(&mut self.files, Err(SCOPE))?;
            let range = self.calls.range(&ranges, self.request.call).ok_or(RANGE)?;
            verify_wrapper_words(observed, &range, &files)?;
            let paths = self.request.source.map(|source| {
                let source = source?;
                self.source?;
                let donor = std::mem::replace(&mut self.donor, Ok(None))?.ok_or(ROLE)?;
                let parameter = spawn.observe_forced_multiline_param(observed.argv(), observed.segment_ends()).ok_or(RANGE)?;
                let rendered = RustcRenderedCalls { observed, parameter: &parameter, declarations: &self.declarations, ordinal };
                let source_range = self.calls.range(&ranges, source.call).ok_or(RANGE)?;
                rustc_source_root_word(observed.argv(), observed.segment_ends(), &parameter, source, source_range.clone(), true)?;
                let compiler = if self.request.logical_words {
                    donor.compiler_word(action, observed, producers, source_range.start).ok().map(|(coordinate, position, output)| {
                        (position, ArtifactSlot { producer: usize::from(coordinate[0]), output })
                    })
                } else { None };
                let donor_range = self.calls.range(&ranges, donor.call);
                let donor = donor.prove_typed(&rendered.logical(), donor_range, producers)?;
                let AnalysisArtifact::Derived { output, .. } = donor.anchor else { return Err(ROLE) };
                let donor_position = donor.positions[2];
                if !(range.end <= source_range.start && source_range.end <= donor_position && donor_position < MAX_WORDS) {
                    return Err(RANGE);
                }
                // Reuse the already verified frame. A foreign artifact root
                // leaves only the optional execution link open.
                let parameter_link = action.context().owner().configuration().slug_configuration()
                    .filter(|configuration| *configuration == primary.output.root().configuration()
                        && parameter.primary == primary.output.path())
                    .map(|configuration| ParameterExecutionLink {
                        configuration: configuration.projection().display_token().to_owned(),
                        parameter,
                    });
                Ok::<_, &'static str>(PathRoles {
                    source: source.label,
                    source_position: source_range.start as u16,
                    donor: ArtifactSlot { producer: usize::from(donor.producer[0]), output },
                    donor_position: donor_position as u16,
                    donor_digest: donor.digest,
                    compiler,
                    parameter_link,
                })
            });
            let logical_words = self.request.logical_words.then(|| {
                if observed.argv().len() > MAX_WORDS {
                    return Err(LOGICAL);
                }
                let primary_roles = primary_output_words(action, observed, primary.output)?;
                let mut words = LogicalWords::capture(observed.argv(), primary_roles)?;
                if let Some(call) = self.stdlib_call
                    && let Some(range) = self.calls.range(&ranges, call)
                    && let Some(grammar) = words.grammar.as_mut()
                {
                    mark_stdlib_operand_grammar(grammar, observed.argv(), observed.segment_ends(), call[0], range);
                }
                Ok(words)
            });
            let env_files = if self.request.logical_words {
                self.roles.as_mut().ok().and_then(|roles| env_file_words(action, observed, producers, |coordinate, _| roles.require(coordinate)).ok()).unwrap_or_default()
            } else { Vec::new() };
            let tree_roles = if self.request.logical_words { tree_words(action, observed, producers, |_| Ok(())) } else { Vec::new() };
            let stdlib_search = self.stdlib_file_roles.take().map(|prepared| {
                let paths=paths.as_ref().and_then(|entry|entry.as_ref().ok()).ok_or("rustc_stdlib_path_donor")?;
                let parameter=&paths.parameter_link.as_ref().ok_or("rustc_stdlib_parameter")?.parameter;
                let rendered=RustcRenderedCalls {observed,parameter,declarations:&self.declarations,ordinal};
                prove_stdlib_search(prepared, &rendered.logical(), self.calls, &ranges, producers, &paths.donor)
                    .map(|(proof, _)| proof)
            });
            Ok(Observation { declarations: self.declarations, primary, wrapper, files, range, paths, logical_words, env_files, tree_roles, stdlib_search })
        })());
    }

    pub(in crate::runtime) fn finish(self) -> Result<Observation<'a>, &'static str> {
        self.observation.unwrap_or(Err(SCOPE))
    }
}

const STDLIB_MEMBER: GraphReceiptError =
    GraphReceiptError::Unsupported("rustc_stdlib_search_member");

/// A single bounded set of borrowed slots. Bind them while writing the
/// direct File body, then fill groups in that node's immutable slot order.
pub(super) struct PendingStdlibMembers<'a> {
    members: Vec<StdlibSearchMember<'a>>,
    grouped: usize,
    directories: usize,
    spare_visits: usize,
    root: &'a str,
}

impl<'a> PendingStdlibMembers<'a> {
    fn new(count: usize, root: &'a str) -> Result<Self, &'static str> {
        if !(1..=MAX_STDLIB_FILES).contains(&count) {
            return Err("rustc_stdlib_search_bound");
        }
        let mut members = Vec::new();
        members
            .try_reserve_exact(count)
            .map_err(|_| "rustc_stdlib_search_bound")?;
        if members.capacity() != count {
            return Err("rustc_stdlib_search_bound");
        }
        Ok(Self {
            members,
            grouped: 0,
            directories: 0,
            spare_visits: 0,
            root,
        })
    }

    pub(super) fn bind(
        &mut self,
        producers: &Producers<'a>,
        file: &AnalysisArtifact,
    ) -> Result<(u32, u32), GraphReceiptError> {
        if self.members.len() == self.members.capacity() || self.grouped != 0 {
            return Err(STDLIB_MEMBER);
        }
        // The exact coordinate is written by the compact direct owner body.
        // The borrowed producer result remains provisional until it finishes.
        let (file, [producer, slot]) =
            ArtifactSlot::resolve(producers, file).map_err(|_| STDLIB_MEMBER)?;
        self.members.push(StdlibSearchMember {
            group: u16::MAX,
            file,
        });
        Ok((u32::from(producer), u32::from(slot)))
    }

    pub(super) fn group(&mut self, group: u16, work: &mut usize) -> Result<(), GraphReceiptError> {
        if self.members.len() != self.members.capacity() || usize::from(group) >= self.members.len()
        {
            return Err(STDLIB_MEMBER);
        }
        let member = self.members.get_mut(self.grouped).ok_or(STDLIB_MEMBER)?;
        if member.group != u16::MAX {
            return Err(STDLIB_MEMBER);
        }
        // The range walks the owner's same immutable slots. Its callback
        // introduces groups in order and repeats an ordinal only on exact
        // dirname equality with the already validated rendered operand.
        let path = member.file.output.path();
        *work = work
            .checked_sub(2 + self.root.len().min(path.len()).div_ceil(64))
            .ok_or(GraphReceiptError::Limit(GraphReceiptLimit::Visits))?;
        if usize::from(group) > self.directories
            || path.len() <= self.root.len() + 1
            || path.ends_with('/')
        {
            return Err(STDLIB_MEMBER);
        }
        if usize::from(group) == self.directories {
            if !path
                .strip_prefix(self.root)
                .is_some_and(|tail| tail.starts_with('/'))
            {
                return Err(STDLIB_MEMBER);
            }
            self.directories += 1;
        } else {
            // Keep both fixed debits, every directory comparison, and
            // the full possible reverse scan from the leaf to the root.
            let tail = path.len() - self.root.len();
            self.spare_visits +=
                self.root.len().div_ceil(64) + (path.len().div_ceil(64) - tail.div_ceil(64));
        }
        member.group = group;
        self.grouped += 1;
        Ok(())
    }

    fn finish(self) -> Result<Vec<StdlibSearchMember<'a>>, &'static str> {
        if self.grouped != self.members.capacity() || self.members.len() != self.grouped {
            return Err("rustc_stdlib_search_member");
        }
        Ok(self.members)
    }
}

fn prove_stdlib_search<'a>(
    prepared: super::PreparedRustcFileRoles<'a>,
    rendered: &RustcLogicalCalls<'_>,
    calls: RustcObservedCalls,
    ranges: &RustcObservedCallRanges,
    producers: &Producers<'a>,
    donor: &ArtifactSlot<'a>,
) -> Result<(StdlibSearchObservation<'a>, usize), &'static str> {
    let count = prepared.owner.stdlib_file_count();
    let range = calls
        .range(ranges, prepared.stdlib)
        .ok_or("rustc_stdlib_search_range")?;
    let root = donor
        .output
        .path()
        .rsplit_once('/')
        .ok_or("rustc_stdlib_path_donor")?
        .0;
    let mut members = PendingStdlibMembers::new(count, root)?;
    let mut phase = super::RustcFileRoleProofPhase::Initial;
    let (_, digest, unused) = prepared
        .prove_with_members(
            rendered,
            calls,
            ranges,
            producers,
            &mut phase,
            Some(&mut members),
        )
        .map_err(|error| match error {
            GraphReceiptError::Limit(limit) => phase.limit_reason(limit),
            _ => "rustc_stdlib_search_member",
        })?;
    // No partial rows are visible before the entire owner/range/parameter receipt finishes.
    let spare = members.spare_visits;
    let members = members.finish()?;
    let unused = unused
        .checked_add(spare)
        .ok_or("rustc_stdlib_search_bound")?;
    Ok((StdlibSearchObservation {
        range: [range.start, range.end],
        members,
        digest,
    }, unused))
}

/// Extra evidence for a single Rustc command selected by the paired graph.
/// No probe, call range or borrowed File survives the per-action callback.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::runtime) enum FamilyRequest {
    Raw,
    Cli,
    Bootstrap { link: bool },
    Env,
    Cargo { toml: bool },
    SingleExtern,
    ExternTrees { env: bool, count: u8 },
    MultiExtern { env: bool, count: u8, direct: u8, search: u16 },
    LinkArg {
        env: bool,
        args: u8,
        count: u8,
        direct: u8,
        search: u16,
    },
    CargoLinks {
        toml: bool,
        trees: u8,
        args: u8,
        direct: u8,
        search: u16,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::runtime) enum WrapperOperand {
    Env,
    Arg,
    Tree(TreeRole),
}

impl WrapperOperand {
    pub(in crate::runtime) fn flag(self) -> &'static str {
        match self {
            Self::Env => "--env-file",
            Self::Arg => "--arg-file",
            Self::Tree(role) => role.flag(),
        }
    }
}

const FAMILY_ENV_VISITS: usize = 2048;
const CARGO_INPUT_VISITS: usize = 8 * FAMILY_ENV_VISITS;
const EXTERN_VISITS: usize = 8192;
const MULTI_EXTERN_VISITS: usize = 3 * EXTERN_VISITS;
pub(in crate::runtime) const MAX_LINK_ROLES: usize = 64;
pub(in crate::runtime) const MAX_WIDE_SEARCH: usize = 213;
pub(in crate::runtime) const MAX_WIDE_TREES: usize = 36;
pub(in crate::runtime) const MAX_LONG_SEARCH: usize = 283;
pub(in crate::runtime) const MAX_LONG_DIRECT: usize = 43;
pub(in crate::runtime) const MAX_LONG_ARGS: usize = 39;

// One special command, never an extension of the ordinary LinkArg envelope.
const CLI_SEARCH: usize = 284;
const CLI_ARGS: usize = 39;
const CLI_TREES: usize = 51;
const CLI_MANIFEST: usize = 86;
const CLI_ROOT: usize = 191;

// Only the envless, transitive link-search form may exceed the common
// wrapper bound. Every argument still needs a distinct primary tree.
fn long_link_batch(search: usize, args: usize, trees: usize) -> bool {
    (MAX_WIDE_SEARCH + 1..=MAX_LONG_SEARCH).contains(&search)
        && (MAX_FILES + 1..=MAX_LONG_ARGS).contains(&args)
        && (args..=MAX_TREE_ROLES).contains(&trees)
}

impl FamilyRequest {
    fn link_args(self) -> usize {
        match self {
            Self::Cli => CLI_ARGS,
            Self::LinkArg { args, .. } | Self::CargoLinks { args, .. } => usize::from(args),
            _ => 0,
        }
    }

    fn input_visits(self) -> usize {
        match self {
            Self::Raw => 0,
            Self::Env | Self::SingleExtern | Self::Bootstrap { .. } => FAMILY_ENV_VISITS,
            Self::Cli | Self::Cargo { .. } | Self::LinkArg { .. } | Self::CargoLinks { .. } => CARGO_INPUT_VISITS,
            Self::ExternTrees { env, count } | Self::MultiExtern { env, count, .. } => {
                // Even an all-literal prefix must pay its registration scan.
                ((usize::from(env) + usize::from(count)).max(1) * FAMILY_ENV_VISITS)
                    .min(CARGO_INPUT_VISITS)
            }
        }
    }

    fn link_visits(self) -> usize {
        match self {
            Self::SingleExtern | Self::ExternTrees { .. } | Self::Bootstrap { link: true } => EXTERN_VISITS,
            Self::Cli | Self::MultiExtern { .. } | Self::LinkArg { .. } | Self::CargoLinks { .. } => {
                MULTI_EXTERN_VISITS
            }
            _ => 0,
        }
    }

    fn link_counts(self) -> Result<Option<[usize; 2]>, &'static str> {
        if let Self::LinkArg {
            env,
            args,
            count,
            direct,
            search,
        } = self
            && usize::from(search) > MAX_WIDE_SEARCH
        {
            let search = usize::from(search);
            let direct = usize::from(direct);
            if env
                || !(1..=MAX_LONG_DIRECT).contains(&direct)
                || !long_link_batch(search, usize::from(args), usize::from(count))
            {
                return Err("rustc_family_link_count");
            }
            return Ok(Some([direct, search]));
        }
        // A wide search always has one complete argument batch. It does
        // not extend the plain extern, cache, or two-env Cargo routes.
        if let Self::LinkArg {
            args,
            direct,
            search,
            ..
        }
        | Self::CargoLinks {
            args,
            direct,
            search,
            ..
        } = self
            && usize::from(search) > MAX_LINK_ROLES
        {
            let n = usize::from(args);
            let shape = match self {
                Self::LinkArg { count, .. } => (n..=MAX_TREE_ROLES).contains(&usize::from(count)),
                Self::CargoLinks { toml, trees, .. } => CargoPrefix::wide(toml, trees).accepts(n),
                _ => false,
            };
            if !shape
                || !(3..=MAX_FILES).contains(&n)
                || !(1..=MAX_FILES).contains(&usize::from(direct))
                || usize::from(search) > MAX_WIDE_SEARCH
            {
                return Err("rustc_family_link_count");
            }
            return Ok(Some([usize::from(direct), usize::from(search)]));
        }
        match self {
            Self::Cli => Ok(Some([1, CLI_SEARCH])),
            Self::SingleExtern | Self::Bootstrap { link: true } => Ok(Some([1, 1])),
            Self::ExternTrees { env, count }
                if (!env || count != 0) && usize::from(count) <= MAX_TREE_ROLES =>
            {
                Ok(Some([1, 1]))
            }
            Self::ExternTrees { .. } => Err("rustc_family_tree_count"),
            Self::CargoLinks {
                toml,
                trees,
                args,
                direct,
                search,
            } => {
                if !CargoPrefix::new(toml, trees).accepts(usize::from(args))
                    || !(1..=MAX_LINK_ROLES).contains(&usize::from(search))
                    || !(1..=search).contains(&u16::from(direct))
                {
                    return Err("rustc_family_link_count");
                }
                Ok(Some([usize::from(direct), usize::from(search)]))
            }
            Self::LinkArg { env, args, count, .. }
                if !(1..=MAX_FILES).contains(&usize::from(args))
                    || (args == 1 && !env && count != 1) =>
            {
                Err("rustc_family_arg_count")
            }
            Self::MultiExtern {
                count,
                direct,
                search,
                ..
            }
            | Self::LinkArg {
                count,
                direct,
                search,
                ..
            } => {
                let args = self.link_args();
                let min_search = if args == 0 { 2 } else { 1 };
                if !(args..=MAX_TREE_ROLES).contains(&usize::from(count))
                    || !(min_search..=MAX_LINK_ROLES).contains(&usize::from(search))
                    || !(1..=search).contains(&u16::from(direct))
                {
                    return Err("rustc_family_link_count");
                }
                Ok(Some([usize::from(direct), usize::from(search)]))
            }
            _ => Ok(None),
        }
    }

    // The fourth window is exclusive. Standalone Cargo has no extern
    // probe and reserves MAX_WORDS for its wrapper instead.
    fn fourth_window(self) -> usize {
        if matches!(self, Self::Cargo { .. }) {
            MAX_WORDS
        } else {
            self.link_visits()
        }
    }

    pub(in crate::runtime) fn quote(self) -> usize {
        super::rustc_sysroot::VISITS
            + super::RUSTC_FILE_ROLE_VISITS
            + self.input_visits()
            + self.fourth_window()
    }

    // Settle each metered window independently after the full proof. The
    // file-role receipt charges the registration scan as well as its rows.
    pub(in crate::runtime) fn unused(
        self,
        [donor, inputs, files, extra]: [usize; 4],
    ) -> Option<usize> {
        (donor <= super::rustc_sysroot::VISITS && inputs <= self.input_visits()
            && files <= super::RUSTC_FILE_ROLE_VISITS
            && extra <= self.fourth_window())
            .then(|| donor + inputs + files + extra)
    }
}

pub(in crate::runtime) struct FamilyLinks<'a> {
    pub(in crate::runtime) direct: Vec<(usize, String, ArtifactSlot<'a>)>,
    pub(in crate::runtime) search: Vec<(usize, ArtifactSlot<'a>)>,
}

// The two AddAll calls traverse independent depsets. Retain only their
// ordered File handles and direct aliases until the current render ends.
struct ExternProbe {
    direct: [usize; 2],
    search: [usize; 2],
    branch: super::rustc_extern::Branch,
    expected: [usize; 2],
    files: Vec<(AnalysisArtifact, String)>,
    contributors: Vec<SearchContributor>,
    work: usize,
}

const LINK: &str = "rustc_family_single_extern";

// A successful direct member paid for the path byte by byte twice:
// direct_file checked the mapper word and finish checked the render.
// Keep the full control-byte and alias scans, both sets of slice checks,
// and one more path comparison for the typed direct/search File join.
fn direct_spare_visits(alias: &str, path: &str) -> usize {
    let path_blocks = path.len().div_ceil(64);
    let slices = 2 + alias.len().div_ceil(64) + path_blocks;
    path.len().saturating_sub(slices) + path.len().saturating_sub(slices + path_blocks)
}

// Keep the final slash offset with the exact immutable File verified by
// the mapper. The rendered comparison needs no second path scan.
struct SearchContributor {
    file: AnalysisArtifact,
    parent_bytes: u16,
}

impl SearchContributor {
    // observe compared the directory as a single slice, then inspected
    // every remaining byte for another slash.
    fn spare_visits(&self) -> usize {
        let bytes = usize::from(self.parent_bytes);
        bytes - bytes.div_ceil(64)
    }

    fn observe(
        file: &AnalysisArtifact,
        word: &str,
        wide: bool,
        work: &mut usize,
    ) -> Result<Self, &'static str> {
        let AnalysisArtifact::Derived { output, .. } = file else {
            return Err(LINK);
        };
        let path = output.path();
        if output.kind() != ActionOutputKind::File || path.len() > MAX_PATH_BYTES {
            return Err(LINK);
        }
        // The callback already supplies the boundary. Compare the prefix
        // once and search just the suffix for any additional slash. Wide
        // searches pay these two slices here and never claim spare_visits.
        let bytes = if wide {
            word.len().min(path.len()).div_ceil(64)
                + path.len().saturating_sub(word.len()).div_ceil(64)
        } else {
            path.len()
        };
        super::rustc_contributors::debit(work, 2 + bytes)?;
        let leaf = path
            .strip_prefix(word)
            .and_then(|tail| tail.strip_prefix('/'))
            .ok_or(LINK)?;
        if word.is_empty() || leaf.as_bytes().contains(&b'/') {
            return Err(LINK);
        }
        Ok(Self {
            file: file.clone(),
            parent_bytes: u16::try_from(word.len()).map_err(|_| LINK)?,
        })
    }

    fn parent(&self) -> Result<&str, &'static str> {
        let AnalysisArtifact::Derived { output, .. } = &self.file else {
            return Err(LINK);
        };
        output
            .path()
            .get(..usize::from(self.parent_bytes))
            .ok_or(LINK)
    }
}

// Local to one complete pair of mapper batches. The directory and
// producer must each be unique. Consuming a full path at most once also
// proves distinct direct producers, without imposing the search order.
struct WideSearch<'a> {
    parents: std::collections::HashSet<&'a str>,
    producers: std::collections::HashSet<usize>,
    files: std::collections::HashMap<&'a str, usize>,
}

impl<'a> WideSearch<'a> {
    fn new<'s>(
        count: usize,
        names: impl ExactSizeIterator<Item = &'s str>,
        work: &mut usize,
    ) -> Result<Self, &'static str> {
        use super::rustc_contributors::debit;
        let max_direct = if count > MAX_WIDE_SEARCH {
            MAX_LONG_DIRECT
        } else {
            MAX_FILES
        };
        if !((MAX_LINK_ROLES + 1..=MAX_LONG_SEARCH).contains(&count)
            && (1..=max_direct).contains(&names.len())
            || count == CLI_SEARCH && names.len() == 1)
        {
            return Err(LINK);
        }
        debit(work, names.len() + 3 * count)?;
        let mut aliases = std::collections::HashSet::new();
        aliases.try_reserve(names.len()).map_err(|_| LINK)?;
        for name in names {
            debit(work, 1 + name.len().div_ceil(64))?;
            if !aliases.insert(name) {
                return Err("rustc_family_direct_member");
            }
        }
        let mut index = Self {
            parents: Default::default(),
            producers: Default::default(),
            files: Default::default(),
        };
        index.parents.try_reserve(count).map_err(|_| LINK)?;
        index.producers.try_reserve(count).map_err(|_| LINK)?;
        index.files.try_reserve(count).map_err(|_| LINK)?;
        Ok(index)
    }

    fn insert(
        &mut self,
        parent: &'a str,
        path: &'a str,
        producer: usize,
        index: usize,
        work: &mut usize,
    ) -> Result<(), &'static str> {
        super::rustc_contributors::debit(
            work,
            3 + parent.len().div_ceil(64) + path.len().div_ceil(64),
        )?;
        if !self.parents.insert(parent)
            || !self.producers.insert(producer)
            || self.files.insert(path, index).is_some()
        {
            return Err("rustc_family_search_member");
        }
        Ok(())
    }

    fn take(&mut self, path: &str, work: &mut usize) -> Result<usize, &'static str> {
        super::rustc_contributors::debit(work, 1 + path.len().div_ceil(64))?;
        self.files.remove(path).ok_or("rustc_family_direct_search")
    }
}

impl ExternProbe {
    fn prepare(
        action: &ConfiguredAction,
        providers: &ProviderCollection,
        calls: &mut RustcObservedCalls,
        expected: [usize; 2],
        mut work: usize,
    ) -> Result<Self, &'static str> {
        let spawn = action.spawn_spec().ok_or(SCOPE)?;
        let binding = super::rustc_mapper::bind_crate_dirname(spawn, providers, &mut work)
            .map_err(|_| "rustc_family_dirname_registration")?;
        let (direct, branch) =
            super::rustc_extern::bind_direct(spawn, providers, &binding, &mut work)?;
        calls.insert(direct)?;
        calls.insert(binding.call)?;
        Ok(Self {
            direct,
            search: binding.call,
            branch,
            expected,
            files: Vec::new(),
            contributors: Vec::new(),
            work,
        })
    }

    fn observe(
        &mut self,
        call: [usize; 2],
        inputs: &[slug_build_api_v2::AnalysisValue],
        words: &[compact_str::CompactString],
    ) -> Result<(), &'static str> {
        let wide = self.expected[1] > MAX_LINK_ROLES;
        if call == self.direct {
            check_link_batch(self.expected[0], self.files.len(), inputs.len(), words.len())?;
            self.files.try_reserve_exact(inputs.len()).map_err(|_| LINK)?;
            for (input, word) in inputs.iter().zip(words) {
                let (file, alias) = super::rustc_extern::direct_file(
                    self.branch, input, word, wide, &mut self.work,
                )?;
                if alias.len() > 256 {
                    return Err(LINK);
                }
                self.files.push((file.clone(), alias.to_owned()));
            }
        } else if call == self.search {
            check_link_batch(self.expected[1], self.contributors.len(), inputs.len(), words.len())?;
            self.contributors.try_reserve_exact(inputs.len()).map_err(|_| LINK)?;
            for (input, word) in inputs.iter().zip(words) {
                let info = super::rustc_contributors::crate_info(input).ok_or(LINK)?;
                let Some(AnalysisValueKind::Artifact(file)) =
                    info.field("output").map(|value| value.kind())
                else {
                    return Err(LINK);
                };
                self.contributors
                    .push(SearchContributor::observe(file, word, wide, &mut self.work)?);
            }
        }
        Ok(())
    }

    fn finish<'p>(
        mut self,
        spawn: &slug_build_api_v2::SpawnSpec,
        rendered: &RustcLogicalCalls<'_>,
        calls: RustcObservedCalls,
        ranges: &RustcObservedCallRanges,
        producers: &Producers<'p>,
        arguments: Option<(&[AnalysisArtifact], LinkPrefix<'_>, &mut usize)>,
    ) -> Result<(FamilyLinks<'p>, usize), &'static str> {
        let direct = calls.range(ranges, self.direct).ok_or(RANGE)?;
        let search = calls.range(ranges, self.search).ok_or(RANGE)?;
        let argv = rendered.observed.argv();
        if [self.files.len(), self.contributors.len()] != self.expected {
            return Err("rustc_family_link_batch");
        }
        check_link_ranges(argv, &direct, &search, self.expected)?;
        rendered.words(self.direct[0], direct.start..search.end)?;
        let multi = search.len() > 1;
        let batch_search = arguments.is_none() && search.len() >= MIN_SEARCH_BATCH;
        let mut wide = if search.len() > MAX_LINK_ROLES {
            Some(WideSearch::new(
                search.len(),
                self.files.iter().map(|(_, alias)| alias.as_str()),
                &mut self.work,
            )?)
        } else {
            None
        };
        let mut links = FamilyLinks { direct: Vec::new(), search: Vec::new() };
        links.search.try_reserve_exact(search.len()).map_err(|_| LINK)?;
        links.direct.try_reserve_exact(direct.len()).map_err(|_| LINK)?;

        // Keep every original local debit, even on a mismatch. Only a
        // completed probe can return unused visits to the shared budget.
        let mut spare = 0usize;
        // Prove every search member, including those with no direct alias.
        // The singleton resolves the direct File as before. Its contributor
        // is checked for exact equality below, independently of allocation.
        for (i, contributor) in self.contributors.iter().enumerate() {
            let file = if multi { &contributor.file } else { &self.files[0].0 };
            let AnalysisArtifact::Derived { owner, output } = file else {
                return Err(LINK);
            };
            let parent = contributor.parent()?;
            let at = search.start + i;
            // Both producer lookups and the exact rendered directory are
            // common. Wide batches pay indexed uniqueness separately.
            let path_blocks = output.path().len().div_ceil(64);
            let word_blocks = ("-Ldependency=".len() + parent.len()).div_ceil(64);
            let prior = if wide.is_some() { 0 } else { i * (1 + word_blocks) };
            super::rustc_contributors::debit(
                &mut self.work,
                4 + 2 * path_blocks + word_blocks + prior,
            )?;
            let (slot, [_, raw_slot]) = ArtifactSlot::resolve(producers, file)?;
            let producer = producers.get(&(owner.clone(), output)).ok_or(LINK)?;
            if raw_slot != 0
                || !slot.output.shares_backing_with(output)
                || !producer.declaration.spawn_spec().is_some_and(|s| s.mnemonic() == "Rustc")
            {
                return Err("rustc_family_search_member");
            }
            if let Some(index) = &mut wide {
                if argv[at].strip_prefix("-Ldependency=") != Some(parent) {
                    return Err("rustc_family_search_member");
                }
                index.insert(parent, slot.output.path(), slot.producer, i, &mut self.work)?;
            } else {
                if links.search.iter().any(|(_, prior)| prior.producer == slot.producer)
                    || !matches_search(argv, search.start, at, parent)
                {
                    return Err("rustc_family_search_member");
                }
                spare += contributor.spare_visits();
            }
            if arguments.is_none() && !batch_search {
                family_input(spawn.inputs(), file, &mut self.work, if multi { 5 } else { 3 })?;
            }
            links.search.push((at, slot));
        }
        let contributors = self.contributors.iter().map(|entry| &entry.file);
        if let Some((args, prefix, remaining)) = arguments {
            link_input_work(search.len(), remaining, &mut self.work, |work| {
                require_link_inputs(spawn.inputs(), args, contributors, prefix, work)
            })?;
        } else if batch_search {
            // The wrapper operands have their own membership proof. Only
            // the link window pays for this walk, just as for small sets.
            require_link_inputs(
                spawn.inputs(),
                &[],
                contributors,
                LinkPrefix::SearchOnly,
                &mut self.work,
            )?;
        }

        // Join by the exact declared output, never by index or basename.
        // The direct and search orders can differ, as can their cardinalities.
        for (i, (file, alias)) in self.files.into_iter().enumerate() {
            let AnalysisArtifact::Derived { owner, output } = &file else {
                return Err(LINK);
            };
            let at = direct.start + i;
            let path = output.path();
            let index = if let Some(index) = &mut wide {
                // Exact rendered slices, alias control bytes, and the
                // typed File comparison in addition to the index probe.
                super::rustc_contributors::debit(
                    &mut self.work,
                    4 + alias.len() + alias.len().div_ceil(64) + 2 * path.len().div_ceil(64),
                )?;
                index.take(path, &mut self.work)?
            } else {
                super::rustc_contributors::debit(
                    &mut self.work,
                    2 + search.len() + path.len() + alias.len() + i * (1 + alias.len().div_ceil(64)),
                )?;
                links.search.iter()
                    .position(|(_, slot)| slot.output.shares_backing_with(output))
                    .ok_or("rustc_family_direct_search")?
            };
            let slot = &links.search[index].1;
            if wide.is_some() && !slot.output.shares_backing_with(output) {
                return Err("rustc_family_direct_search");
            }
            let contributor = &self.contributors[index].file;
            let AnalysisArtifact::Derived { owner: other, .. } = contributor else {
                return Err(LINK);
            };
            if !std::sync::Arc::ptr_eq(owner.configuration_backing(), other.configuration_backing()) {
                let bytes = owner.configuration().len().min(other.configuration().len());
                super::rustc_contributors::debit(&mut self.work, bytes.div_ceil(256))?;
            }
            if contributor != &file
                || wide.is_none() && links.direct.iter().any(|(_, name, prior)| {
                    *name == alias || prior.producer == slot.producer
                })
                || !matches_direct(&argv[at], &alias, path)
            {
                return Err("rustc_family_direct_member");
            }
            if wide.is_none() {
                spare += direct_spare_visits(&alias, path);
            }
            links.direct.push((at, alias, ArtifactSlot {
                producer: slot.producer,
                output: slot.output,
            }));
        }
        Ok((links, self.work.checked_add(spare).ok_or(LINK)?))
    }
}

fn check_link_batch(
    expected: usize,
    previous: usize,
    inputs: usize,
    words: usize,
) -> Result<(), &'static str> {
    if previous != 0 || inputs != expected || words != expected {
        return Err("rustc_family_link_batch");
    }
    Ok(())
}

fn check_link_ranges(
    argv: &[String],
    direct: &Range<usize>,
    search: &Range<usize>,
    expected: [usize; 2],
) -> Result<(), &'static str> {
    if [direct.len(), search.len()] != expected || direct.end != search.start || search.end > argv.len() {
        return Err(RANGE);
    }
    Ok(())
}

fn matches_search(argv: &[String], start: usize, at: usize, parent: &str) -> bool {
    argv[at].strip_prefix("-Ldependency=") == Some(parent)
        && !argv[start..at].contains(&argv[at])
}

#[test]
fn single_extern_ranges_bind_alias_and_directory_to_one_file() {
    let argv = ["--extern=alias=bin/libother.rlib", "-Ldependency=bin"].map(str::to_owned);
    let path = "bin/libother.rlib";
    assert_eq!(check_link_ranges(&argv, &(0..1), &(1..2), [1, 1]), Ok(()));
    assert!(matches_direct(&argv[0], "alias", path));
    assert!(!matches_direct(&argv[0], "other", path));
    assert!(!matches_direct(&argv[0], "alias", "bin/libalias.rlib"));
    assert!(!matches_direct("--extern=alias=x=y", "alias=x", "y"));
    assert!(matches_direct("--extern=alias=x=y", "alias", "x=y"));
    assert!(check_link_ranges(&argv, &(0..2), &(1..2), [1, 1]).is_err());
    assert!(check_link_ranges(&argv, &(0..1), &(2..3), [1, 1]).is_err());
    assert!(matches_search(&argv, 1, 1, "bin"));
    let wrong = [argv[0].clone(), "-Ldependency=other".to_owned()];
    assert!(!matches_search(&wrong, 1, 1, "bin"));
}

#[test]
fn direct_slice_settlement_retains_alias_path_and_typed_comparisons() {
    let path = "x".repeat(128);
    assert_eq!(direct_spare_visits("alias", "x"), 0);
    assert_eq!(direct_spare_visits(&"x".repeat(64), &path), 256 - 2 * 5 - 2);
    assert_eq!(direct_spare_visits(&"x".repeat(65), &path), 256 - 2 * 6 - 2);
    let longer = format!("{path}x");
    assert_eq!(direct_spare_visits("alias", &longer), 258 - 2 * 6 - 3);
}

#[test]
fn verified_search_directory_retains_the_exact_mapper_boundary() {
    use slug_build_api_v2::AnalysisConfiguredTargetKey;

    let root = crate::runtime::configured_output::test_root();
    let file = AnalysisArtifact::Derived {
        owner: AnalysisConfiguredTargetKey::new(
            CanonicalLabel::parse("@@//:dep").unwrap(),
            root.configuration().canonical_bytes(),
        ),
        output: ActionOutput::new(root, "a/λ/lib.rlib", ActionOutputKind::File),
    };
    let path = file.path();
    let parent = path.strip_suffix("/lib.rlib").unwrap();
    let cost = 2 + path.len();
    let mut work = cost;
    let entry = SearchContributor::observe(&file, parent, false, &mut work).unwrap();
    assert_eq!(work, 0);
    assert_eq!(
        cost - entry.spare_visits(),
        2 + parent.len().div_ceil(64) + "/lib.rlib".len()
    );
    assert!(SearchContributor::observe(&file, parent, false, &mut (cost - 1)).is_err());
    let mut work = cost;
    let ancestor = parent.strip_suffix("/λ").unwrap();
    let wide_cost = 2 + parent.len().div_ceil(64) + 1;
    let mut exact = wide_cost;
    assert!(SearchContributor::observe(&file, parent, true, &mut exact).is_ok());
    assert_eq!(exact, 0);
    assert!(SearchContributor::observe(&file, parent, true, &mut (wide_cost - 1)).is_err());
    let mut wrong = wide_cost;
    assert!(SearchContributor::observe(&file, ancestor, true, &mut wrong).is_err());
    assert!(SearchContributor::observe(&file, ancestor, false, &mut work).is_err());
    assert_eq!(work, 0);
    for wrong in ["", &format!("{parent}/"), &format!("{parent}/lib"), &path] {
        let mut work = cost;
        assert!(SearchContributor::observe(&file, wrong, false, &mut work).is_err());
        assert_eq!(work, 0);
    }
    assert_eq!(entry.parent(), Ok(parent));
    let argv = [
        format!("-Ldependency={parent}"),
        format!("-Ldependency={parent}/extra"),
        format!("-Ldependency={parent}"),
    ];
    assert!(matches_search(&argv, 0, 0, entry.parent().unwrap()));
    assert!(!matches_search(&argv, 0, 1, entry.parent().unwrap()));
    assert!(!matches_search(&argv, 0, 2, entry.parent().unwrap()));
}

#[test]
fn wide_search_indexes_exact_paths_parents_producers_and_aliases() {
    let new = |work: &mut usize| WideSearch::new(65, ["b", "a"].into_iter(), work);
    let mut left = MULTI_EXTERN_VISITS;
    assert!(WideSearch::new(65, ["a", "a"].into_iter(), &mut left).is_err());
    for duplicate in [("a", "a/other", 8), ("b", "b/lib", 7), ("b", "a/lib", 8)] {
        let mut index = new(&mut left).unwrap();
        index.insert("a", "a/lib", 7, 0, &mut left).unwrap();
        assert!(
            index
                .insert(duplicate.0, duplicate.1, duplicate.2, 1, &mut left)
                .is_err()
        );
    }
    let check = |work: &mut usize| {
        let mut index = new(work)?;
        index.insert("a", "a/lib", 7, 0, work)?;
        index.insert("b", "b/lib", 8, 1, work)?;
        assert_eq!(index.take("b/lib", work)?, 1);
        assert_eq!(index.take("a/lib", work)?, 0);
        Ok::<_, &'static str>(index)
    };
    let cost = 3 * 65 + 2 + 2 * 2 + 2 * 5 + 2 * 2;
    let mut exact = cost;
    let mut index = check(&mut exact).unwrap();
    assert_eq!(exact, 0);
    assert!(check(&mut (cost - 1)).is_err());
    assert!(index.take("b/lib", &mut left).is_err());
    assert!(index.take("c/lib", &mut left).is_err());
}

#[test]
fn multi_extern_batches_and_ranges_keep_independent_orders_and_counts() {
    let mut argv = [
        "--extern=alias=a/libx.rlib", "-Ldependency=b", "-Ldependency=a",
    ].map(str::to_owned);
    assert!(check_link_batch(1, 0, 1, 1).is_ok());
    assert!(check_link_batch(2, 0, 2, 2).is_ok());
    assert!(check_link_batch(2, 0, 3, 2).is_err());
    assert!(check_link_batch(2, 0, 2, 1).is_err());
    assert!(check_link_batch(2, 2, 2, 2).is_err());
    assert!(check_link_ranges(&argv, &(0..1), &(1..3), [1, 2]).is_ok());
    assert!(check_link_ranges(&argv, &(0..1), &(1..3), [2, 1]).is_err());
    assert!(check_link_ranges(&argv, &(0..1), &(1..4), [1, 3]).is_err());
    assert!(matches_direct(&argv[0], "alias", "a/libx.rlib"));
    assert!(matches_search(&argv, 1, 1, "b"));
    assert!(matches_search(&argv, 1, 2, "a"));
    assert!(!matches_search(&argv, 1, 2, "b"));
    argv[2] = argv[1].clone();
    assert!(!matches_search(&argv, 1, 2, "b"));
}

pub(in crate::runtime) struct FamilyProbe<'a> {
    action: &'a ConfiguredAction,
    request: FamilyRequest,
    calls: RustcObservedCalls,
    donor: SysrootDonor<'a>,
    files: super::PreparedRustcFileRoles<'a>,
    cli: Option<CliRegistration<'a>>,
    arg_call: Option<[usize; 2]>,
    arguments: Option<Vec<AnalysisArtifact>>,
    remaining_inputs: usize,
    cargo_setup: usize,
    link: Option<Result<ExternProbe, &'static str>>,
}

pub(in crate::runtime) struct FamilyPaths<'a> {
    // Diagnostic only. No File identity is inferred from the spelling.
    pub(in crate::runtime) primary_has_plus: bool,
    pub(in crate::runtime) unused_visits: [usize; 4],
    pub(in crate::runtime) bootstrap: Option<ArtifactSlot<'a>>,
    pub(in crate::runtime) cli: Option<CliPaths<'a>>,
    pub(in crate::runtime) link: Option<FamilyLinks<'a>>,
    pub(in crate::runtime) donor: ArtifactSlot<'a>,
    pub(in crate::runtime) position: usize,
    pub(in crate::runtime) stdlib: StdlibSearchObservation<'a>,
    pub(in crate::runtime) operands: Vec<(u16, WrapperOperand, ArtifactSlot<'a>)>,
}

pub(in crate::runtime) struct CliPaths<'a> {
    pub(in crate::runtime) root: ArtifactSlot<'a>,
    pub(in crate::runtime) primary: ArtifactSlot<'a>,
    pub(in crate::runtime) files: [ArtifactSlot<'a>; 2],
}

// The forced crate root and wrapper manifest use different map_each calls.
// Keep their registrations with this probe until both ranges are observed.
struct CliRegistration<'a> {
    manifest: usize,
    root_call: [usize; 2],
    root: &'a AnalysisArtifact,
    files: [AnalysisArtifact; 2],
}

impl<'a> CliRegistration<'a> {
    fn prepare(
        action: &'a ConfiguredAction,
        providers: &ProviderCollection,
        flags: usize,
        calls: &mut RustcObservedCalls,
        work: &mut usize,
    ) -> Result<Self, &'static str> {
        use super::rustc_contributors::debit;
        use super::rustc_mapper::MAX_MAPPER_SOURCE_ROWS;
        use super::rustc_mapper::PinnedFileMapper;
        use super::rustc_mapper::pinned_file_mapper;
        let spawn = action.spawn_spec().ok_or(SCOPE)?;
        let segments = spawn.command_line().segments();
        let (
            Some(RetainedCommandLineSegment::ArgsSnapshot(wrapper)),
            Some(RetainedCommandLineSegment::ArgsSnapshot(parameter)),
        ) = (segments.first(), segments.get(flags))
        else {
            return Err(SCOPE);
        };
        let wrapper = wrapper.recipe().calls();
        if wrapper.len() > 128 || spawn.mnemonic() != "Rustc" {
            return Err(SCOPE);
        }
        debit(work, 12 + wrapper.len() + 2 * MAX_MAPPER_SOURCE_ROWS)?;
        let owner = action.context().owner().artifact_owner();
        let primary = action.outputs().first().ok_or(ROLE)?;
        if owner.label() != &CanonicalLabel::parse("@@//app/slug_cli_v2:slug").map_err(|_| SCOPE)?
            || primary.kind() != ActionOutputKind::File
            || primary.path().len() > MAX_PATH_BYTES
        {
            return Err(SCOPE);
        }
        let mut check_owner = |selected: &slug_build_api_v2::AnalysisConfiguredTargetKey| {
            if !std::sync::Arc::ptr_eq(
                owner.configuration_backing(),
                selected.configuration_backing(),
            ) {
                let bytes = owner
                    .configuration()
                    .len()
                    .min(selected.configuration().len());
                debit(work, bytes.div_ceil(256))?;
            }
            (selected == &owner).then_some(()).ok_or(ROLE)
        };
        let mut manifest = None;
        for (index, call) in wrapper.iter().enumerate() {
            let RetainedArgCall::AddAll(vector) = call else {
                continue;
            };
            let options = vector.options();
            if options.format_each.as_deref() != Some("cargo_manifest_dir=%s") {
                continue;
            }
            if manifest.is_some()
                || options.before_each.as_deref() != Some("--subst")
                || options.arg_name.is_some()
                || options.join_with.is_some()
                || options.format_joined.is_some()
                || options.terminate_with.is_some()
                || options.uniquify
                || !options.omit_if_empty
                || options.expand_directories
            {
                return Err(ROLE);
            }
            let RetainedVectorSource::Mapped {
                inputs: RetainedArgsInputs::Sequence(values),
                mapper,
                ..
            } = vector.source()
            else {
                return Err(ROLE);
            };
            let [value] = values.as_ref() else {
                return Err(ROLE);
            };
            let AnalysisValueKind::Artifact(AnalysisArtifact::Derived {
                owner: selected,
                output,
            }) = value.kind()
            else {
                return Err(ROLE);
            };
            check_owner(selected)?;
            if !output.shares_backing_with(primary)
                || pinned_file_mapper(mapper.published_callable())
                    != Some(PinnedFileMapper::Dirname)
            {
                return Err(ROLE);
            }
            manifest = Some(index);
        }
        let manifest = manifest.ok_or(ROLE)?;
        let retained =
            super::retained_rustc_crate_root(parameter.recipe().calls().first().ok_or(ROLE)?)
                .ok_or(ROLE)?;
        let root = retained.0;
        let AnalysisArtifact::Derived {
            owner: selected, ..
        } = root
        else {
            return Err(ROLE);
        };
        check_owner(selected)?;
        if retained.1.source.data().reachable.len() > MAX_MAPPER_SOURCE_ROWS
            || !super::pinned_rustc_crate_root_mapper(retained.1)
        {
            return Err(ROLE);
        }
        let root_call = [flags, 0];
        calls.insert([0, manifest])?;
        calls.insert(root_call)?;
        let files = super::cli_compile_data(providers, work)?;
        Ok(Self {
            manifest,
            root_call,
            root,
            files,
        })
    }

    fn capture<'p>(
        &self,
        action: &'p ConfiguredAction,
        rendered: &RustcLogicalCalls<'_>,
        calls: RustcObservedCalls,
        ranges: &RustcObservedCallRanges,
        producers: &Producers<'p>,
        work: &mut usize,
    ) -> Result<CliPaths<'p>, &'static str> {
        use super::rustc_contributors::debit;
        let primary = action.outputs().first().ok_or(ROLE)?;
        let argv = rendered.observed.argv();
        let manifest = calls.range(ranges, [0, self.manifest]).ok_or(RANGE)?;
        let root = calls.range(ranges, self.root_call).ok_or(RANGE)?;
        let (lines, _) = rendered.words(self.root_call[0], root.clone())?;
        debit(
            work,
            6 + primary.path().len() + primary.path().len().div_ceil(64),
        )?;
        if !cli_ranges(argv, primary.path(), manifest, root, lines) {
            return Err(RANGE);
        }
        let AnalysisArtifact::Derived { owner, output } = self.root else {
            return Err(ROLE);
        };
        if output.path().len() > MAX_PATH_BYTES {
            return Err(ROLE);
        }
        debit(
            work,
            6 + output.path().len() + 3 * output.path().len().div_ceil(64),
        )?;
        let (root, [producer, slot]) = ArtifactSlot::resolve(producers, self.root)?;
        let declared = producers.get(&(owner.clone(), primary)).ok_or(ROLE)?;
        if declared.slot != 0
            || declared.ordinal != rendered.ordinal
            || !std::ptr::eq(declared.declaration, action)
            || !root.output.shares_backing_with(output)
            || super::rustc_crate_root_producer(producers, self.root, &argv[CLI_ROOT])
                != Some((u32::from(producer), u32::from(slot)))
        {
            return Err(ROLE);
        }
        let mut resolve = |file: &AnalysisArtifact| {
            let AnalysisArtifact::Derived { owner, output } = file else {
                return Err(ROLE);
            };
            if output.path().len() > MAX_PATH_BYTES {
                return Err(ROLE);
            }
            debit(work, 4 + 2 * output.path().len().div_ceil(64))?;
            let (slot, [_, index]) = ArtifactSlot::resolve(producers, file)?;
            let producer = producers.get(&(owner.clone(), output)).ok_or(ROLE)?;
            if index != 0
                || producer.ordinal == rendered.ordinal
                || !slot.output.shares_backing_with(output)
                || !producer
                    .declaration
                    .spawn_spec()
                    .is_some_and(|spawn| spawn.mnemonic() == "Rustc")
            {
                return Err(ROLE);
            }
            Ok(slot)
        };
        let files = [resolve(&self.files[0])?, resolve(&self.files[1])?];
        if files[0].producer == files[1].producer {
            return Err(ROLE);
        }
        Ok(CliPaths {
            root,
            primary: ArtifactSlot {
                producer: rendered.ordinal as usize,
                output: primary,
            },
            files,
        })
    }
}

fn cli_ranges(
    argv: &[String],
    primary: &str,
    manifest: Range<usize>,
    root: Range<usize>,
    lines: Range<usize>,
) -> bool {
    let Some((parent, leaf)) = primary.rsplit_once('/') else {
        return false;
    };
    !parent.is_empty()
        && !leaf.is_empty()
        && manifest == (CLI_MANIFEST - 1..CLI_MANIFEST + 1)
        && root == (CLI_ROOT..CLI_ROOT + 1)
        && lines == (0..1)
        && argv.len() > CLI_ROOT
        && argv[CLI_MANIFEST - 1] == "--subst"
        && argv[CLI_MANIFEST].strip_prefix("cargo_manifest_dir=") == Some(parent)
}

// Bound observer dispatch even if the render later refuses a large
// vector. Count every edge, including shared children, before attaching
// the visitor. This is only an upper bound, never evidence of File order.
fn bound_arg_visits(
    set: &slug_build_api_v2::AnalysisDepset,
    depth: usize,
    remaining: &mut usize,
) -> Result<(), &'static str> {
    const LIMIT: &str = "rustc_family_arg_work";
    if depth == 0 {
        return Err(LIMIT);
    }
    let slots = set.successors();
    *remaining = remaining.checked_sub(1 + slots.len()).ok_or(LIMIT)?;
    for slot in slots {
        if let slug_build_api_v2::AnalysisDepsetSuccessor::Transitive(child) = slot {
            bound_arg_visits(&child, depth - 1, remaining)?;
        }
    }
    Ok(())
}

// RetainedArgsDepset::render uses Depset::visit. Both its ordinary and
// topological walks select each physical node at most once for emission
// and deduplicate leaves before File dispatch. Count every edge, but charge
// a shared body once. Direct slots bound callbacks even for equal leaves.
// The bounded worklist replaces recursion for these larger graphs.
fn wide_arg_slots(
    root: &slug_build_api_v2::AnalysisDepset,
    mut shape: usize,
    work: &mut usize,
) -> Result<usize, &'static str> {
    use super::rustc_contributors::debit;
    use slug_build_api_v2::AnalysisDepsetSuccessor;

    const LIMIT: &str = "rustc_family_arg_shape";
    let mut seen = std::collections::HashSet::new();
    let mut pending = Vec::new();
    let mut direct = 0;
    debit(work, 1)?;
    pending.try_reserve(1).map_err(|_| LIMIT)?;
    pending.push(root.clone());
    while let Some(node) = pending.pop() {
        // The guard retains the backing store. Never use a path, leaf
        // value or unguarded pointer as an identity for traversal.
        debit(work, 2)?;
        seen.try_reserve(1).map_err(|_| LIMIT)?;
        if !seen.insert(node.node_identity()) {
            continue;
        }
        let slots = node.successors();
        let cost = 1 + slots.len();
        shape = shape.checked_sub(cost).ok_or(LIMIT)?;
        debit(work, cost)?;
        for slot in slots {
            match slot {
                AnalysisDepsetSuccessor::Direct(_) => direct += 1,
                AnalysisDepsetSuccessor::Transitive(child) => {
                    debit(work, 1)?;
                    pending.try_reserve(1).map_err(|_| LIMIT)?;
                    pending.push(child);
                }
            }
        }
    }
    Ok(direct)
}

fn cargo_wrapper_spare<T>(setup: usize, argv: &[String], trees: &[(u16, TreeRole, T)]) -> usize {
    // tree_words can omit a failed group. Only settle when both complete
    // groups occupy the pinned positions and every operand was observed.
    let [
        (18, TreeRole::OutDir, _),
        (20, TreeRole::SubstDir, _),
        (22, TreeRole::SubstDir, _),
    ] = trees
    else {
        return 0;
    };
    let Some(prefix) = argv.get(..23) else {
        return 0;
    };
    // Retain five full prefix passes and the Cargo File lookup/comparison
    // rate for every operand, including literals and both halves of a subst.
    let spare = MAX_WORDS.saturating_sub(setup).saturating_sub(5 * 23);
    prefix[2..].iter().step_by(2).fold(spare, |left, value| {
        left.saturating_sub(4 + 5 * value.len().div_ceil(64))
    })
}

#[test]
fn standalone_cargo_settles_only_its_reserved_wrapper_window() {
    let cargo = FamilyRequest::Cargo { toml: true };
    assert_eq!(FamilyRequest::Cargo { toml: false }.quote(), cargo.quote());
    assert_eq!(cargo.link_counts(), Ok(None));
    assert_eq!(cargo.link_visits(), 0);
    assert_eq!(
        cargo.quote(),
        super::rustc_sysroot::VISITS
            + super::RUSTC_FILE_ROLE_VISITS
            + CARGO_INPUT_VISITS
            + MAX_WORDS
    );
    let trees = [
        (18, TreeRole::OutDir, ()),
        (20, TreeRole::SubstDir, ()),
        (22, TreeRole::SubstDir, ()),
    ];
    let setup = 4 * 12 + 2 * 4;
    let mut prefix = vec!["x".to_owned(); 23];
    let spare = MAX_WORDS - setup - 5 * 23 - 11 * (4 + 5);
    assert_eq!(cargo_wrapper_spare(setup, &prefix, &trees), spare);
    assert_eq!(cargo.unused([0, 0, 0, spare]), Some(spare));
    assert_eq!(cargo.unused([0, 0, 0, MAX_WORDS + 1]), None);
    assert_eq!(FamilyRequest::Env.unused([0, 0, 0, 1]), None);
    prefix[22] = "x".repeat(65);
    assert_eq!(cargo_wrapper_spare(setup, &prefix, &trees), spare - 5);
    assert_eq!(cargo_wrapper_spare(MAX_WORDS, &prefix, &trees), 0);
    assert_eq!(cargo_wrapper_spare(setup, &prefix, &trees[1..]), 0);
    let mut incomplete = trees;
    incomplete[0].1 = TreeRole::SubstDir;
    assert_eq!(cargo_wrapper_spare(setup, &prefix, &incomplete), 0);
}

// rustc.bzl:1938 registers the script as the executable, separately
// from compile_inputs. The compiler proof established the symlink and
// its Source. Require that exact output again on this render, then pay
// for the extra framed argv digest before constructing the logical view.
fn bootstrap_launch(
    invocation: &RetainedSpawnInvocation,
    script: &ArtifactSlot<'_>,
    argv: &[String],
    primary: &ActionOutput,
    work: &mut usize,
) -> Result<bool, &'static str> {
    use super::rustc_contributors::debit;

    debit(work, 4)?;
    let executable = match invocation {
        RetainedSpawnInvocation::Executable(SpawnExecutable::Artifact(file)) => file,
        RetainedSpawnInvocation::Executable(SpawnExecutable::FilesToRun(run)) => {
            run.executable().ok_or(ROLE)?
        }
        _ => return Err(ROLE),
    };
    let AnalysisArtifact::Derived { output, .. } = executable else {
        return Err(ROLE);
    };
    if !output.shares_backing_with(script.output)
        || output.kind() != ActionOutputKind::File
        || primary.kind() != ActionOutputKind::File
        || output.path().len() > MAX_PATH_BYTES
        || primary.path().len() > MAX_PATH_BYTES
        || argv.len() > MAX_WORDS
    {
        return Err(ROLE);
    }
    debit(
        work,
        output.path().len().div_ceil(64) + primary.path().len(),
    )?;
    if argv.first().map(String::as_str) != Some(output.path()) {
        return Err(RANGE);
    }
    for word in argv {
        debit(work, 1 + (4 + word.len()).div_ceil(64))?;
    }
    Ok(primary.path().contains('+'))
}

#[test]
fn bootstrap_launch_charges_the_exact_executable_and_logical_digest() {
    use slug_build_api_v2::AnalysisConfiguredTargetKey;
    use slug_build_api_v2::FilesToRunProvider;

    let root = crate::runtime::configured_output::test_root();
    let output = |name: &str| ActionOutput::new(root.clone(), name, ActionOutputKind::File);
    let script = output("bootstrap.sh");
    let primary = output("external/rules_rust+/wrapper");
    let slot = ArtifactSlot {
        producer: 7,
        output: &script,
    };
    let file = |output| AnalysisArtifact::Derived {
        owner: AnalysisConfiguredTargetKey::new(
            CanonicalLabel::parse("@@//:script").unwrap(),
            root.configuration().canonical_bytes(),
        ),
        output,
    };
    let launch =
        |output| RetainedSpawnInvocation::Executable(SpawnExecutable::Artifact(file(output)));
    let direct = launch(script.clone());
    let run = RetainedSpawnInvocation::Executable(SpawnExecutable::FilesToRun(
        FilesToRunProvider::single_executable_without_support(file(script.clone())),
    ));
    let mut argv = vec![
        script.path().to_owned(),
        "--".into(),
        "rustc".into(),
        "x".repeat(61),
    ];
    let cost = 4
        + script.path().len().div_ceil(64)
        + primary.path().len()
        + argv
            .iter()
            .map(|word| 1 + (4 + word.len()).div_ceil(64))
            .sum::<usize>();
    for invocation in [&direct, &run] {
        let mut exact = cost;
        assert_eq!(
            bootstrap_launch(invocation, &slot, &argv, &primary, &mut exact),
            Ok(true)
        );
        assert_eq!(exact, 0);
        assert!(bootstrap_launch(invocation, &slot, &argv, &primary, &mut (cost - 1)).is_err());
    }
    let wrong = launch(output("bootstrap.sh"));
    let mut left = FAMILY_ENV_VISITS;
    assert!(bootstrap_launch(&wrong, &slot, &argv, &primary, &mut left).is_err());
    argv[0].push_str(".other");
    assert_eq!(
        bootstrap_launch(&direct, &slot, &argv, &primary, &mut left),
        Err(RANGE)
    );
    for link in [false, true] {
        let request = FamilyRequest::Bootstrap { link };
        let links = if link { EXTERN_VISITS } else { 0 };
        assert_eq!(request.link_counts(), Ok(link.then_some([1, 1])));
        assert_eq!(request.quote(), FamilyRequest::Env.quote() + links);
        assert_eq!(
            request.unused([0, FAMILY_ENV_VISITS - cost, 0, links]),
            Some(FAMILY_ENV_VISITS - cost + links)
        );
        assert_eq!(request.unused([0, FAMILY_ENV_VISITS + 1, 0, 0]), None);
        assert_eq!(request.unused([0, 0, 0, links + 1]), None);
    }
}

impl<'a> FamilyProbe<'a> {
    pub(in crate::runtime) fn is_bootstrap(&self) -> bool {
        matches!(self.request, FamilyRequest::Bootstrap { .. })
    }

    pub(super) fn prepare(
        action: &'a ConfiguredAction,
        providers: &ProviderCollection,
        request: FamilyRequest,
    ) -> Result<Self, &'static str> {
        let link_counts = request.link_counts()?;
        let donor = SysrootDonor::admit(action)?;
        let mut calls = RustcObservedCalls::new(donor.call);
        let files = super::PreparedRustcFileRoles::for_action(action, &mut calls)
            .map_err(|_| "rustc_family_file_registration")?;
        let link = if let Some(expected) = link_counts {
            Some(Ok(ExternProbe::prepare(
                action, providers, &mut calls, expected, request.link_visits(),
            )?))
        } else {
            None
        };
        let mut arguments = Vec::new();
        let mut remaining_inputs = request.input_visits();
        let cli = if matches!(request, FamilyRequest::Cli) {
            Some(CliRegistration::prepare(
                action,
                providers,
                donor.call[0],
                &mut calls,
                &mut remaining_inputs,
            )?)
        } else {
            None
        };
        let mut cargo_setup = 0;
        let link_args = request.link_args();
        let arg_call = if matches!(request, FamilyRequest::Cargo { .. }) || link_args != 0 {
            let (call, args, registrations) =
                select_wrapper_arg_files(action.spawn_spec().ok_or(SCOPE)?.command_line())
                    .map_err(|_| "rustc_family_arg_call")?;
            // The legacy Cargo quote covers registration, dispatch and
            // prefix checks. New requests settle the actual scans and
            // callback count only after a complete capture.
            if link_counts.is_some_and(|[_, search]| search > MAX_LINK_ROLES) {
                super::rustc_contributors::debit(&mut remaining_inputs, registrations)?;
                let slots = wide_arg_slots(args, MAX_WORDS / 4, &mut remaining_inputs)?;
                if slots < link_args || remaining_inputs < slots {
                    return Err("rustc_family_arg_work");
                }
            } else {
                let mut allowance = MAX_WORDS / 4;
                bound_arg_visits(args, 16, &mut allowance)?;
                let shape = MAX_WORDS / 4 - allowance;
                if link_args != 0 {
                    super::rustc_contributors::debit(&mut remaining_inputs, registrations + shape)?;
                    if remaining_inputs < shape {
                        return Err("rustc_family_arg_work");
                    }
                } else {
                    // Selection, env and two tree registration walks, plus
                    // the complete shape preflight and bounded File dispatch.
                    cargo_setup = 4 * registrations + 2 * shape;
                }
            }
            let coordinate = [0, call as usize];
            calls.insert(coordinate)?;
            arguments
                .try_reserve_exact(if link_args != 0 { link_args } else { 3 })
                .map_err(|_| ROLE)?;
            Some(coordinate)
        } else {
            None
        };
        Ok(Self {
            action,
            request,
            calls,
            donor,
            files,
            cli,
            arg_call,
            arguments: Some(arguments),
            remaining_inputs,
            cargo_setup,
            link,
        })
    }

    // Split the two mutable borrows so both callbacks can run during one
    // render. The slot refers to the same sorted selection as the ranges.
    pub(in crate::runtime) fn callbacks(
        &mut self,
    ) -> (
        impl FnMut(usize, &[slug_build_api_v2::AnalysisValue], &[compact_str::CompactString]) + '_,
        impl FnMut(&AnalysisArtifact) + '_,
    ) {
        let calls = self.calls.as_slice();
        let link = &mut self.link;
        let arguments = &mut self.arguments;
        let remaining = &mut self.remaining_inputs;
        let link_args = self.request.link_args();
        (
            move |slot: usize, inputs: &[slug_build_api_v2::AnalysisValue], words: &[compact_str::CompactString]| {
                if let Some(Ok(probe)) = link
                    && let Err(reason) = probe.observe(calls[slot], inputs, words)
                {
                    *link = Some(Err(reason));
                }
            },
            move |file: &AnalysisArtifact| {
                if link_args != 0 && super::rustc_contributors::debit(remaining, 1).is_err() {
                    *arguments = None;
                    return;
                }
                let limit = if link_args != 0 { link_args } else { 3 };
                match arguments {
                    Some(files) if files.len() < limit => files.push(file.clone()),
                    Some(_) => *arguments = None,
                    None => {}
                }
            },
        )
    }

    pub(in crate::runtime) fn selection(&self) -> (RustcObservedCalls, Option<usize>) {
        // Calls are sorted by coordinate. The wrapper can precede both
        // previously selected rustc calls.
        let slot = self
            .arg_call
            .and_then(|call| self.calls.as_slice().binary_search(&call).ok());
        (self.calls, slot)
    }

    pub(super) fn capture<'p>(
        self,
        ordinal: u32,
        action: &'p ConfiguredAction,
        observed: Option<&ObservedSpawnArguments<'_>>,
        ranges: &RustcObservedCallRanges,
        declarations: &[u8; 32],
        producers: &Producers<'p>,
        bootstrap: Option<ArtifactSlot<'p>>,
    ) -> Result<FamilyPaths<'p>, &'static str>
    where
        'a: 'p,
    {
        if !std::ptr::eq(action, self.action) || self.is_bootstrap() != bootstrap.is_some() {
            return Err(SCOPE);
        }
        let spawn = action.spawn_spec().ok_or(SCOPE)?;
        let observed = observed.ok_or("rustc_family_render_unavailable")?;
        if !observed.execution_directories_for(spawn) {
            return Err("rustc_family_render_context");
        }
        let mut remaining = self.remaining_inputs;
        let parameter;
        let (rendered, primary_has_plus) = if let Some(script) = bootstrap.as_ref() {
            let primary_has_plus = bootstrap_launch(
                spawn.invocation(),
                script,
                observed.argv(),
                action.outputs().first().ok_or(SCOPE)?,
                &mut remaining,
            )?;
            (
                RustcLogicalCalls::bootstrap(observed, declarations, ordinal)?,
                primary_has_plus,
            )
        } else {
            parameter = spawn
                .observe_forced_multiline_param(observed.argv(), observed.segment_ends())
                .ok_or("rustc_family_forced_multiline")?;
            let forced = RustcRenderedCalls {
                observed,
                parameter: &parameter,
                declarations,
                ordinal,
            };
            (forced.logical(), parameter.primary.contains('+'))
        };
        let range = self.calls.range(ranges, self.donor.call);
        let spare_donor = self.donor.ordered_spare_visits();
        let spare_files = self.files.owner.ordered_spare_visits();
        let proof = self.donor.prove_typed(&rendered, range, producers)?;
        let (donor, coordinate) = ArtifactSlot::resolve(producers, proof.anchor)?;
        if coordinate != proof.producer {
            return Err(ROLE);
        }
        let (stdlib, unused_files) =
            prove_stdlib_search(self.files, &rendered, self.calls, ranges, producers, &donor)?;
        let cli = self
            .cli
            .as_ref()
            .map(|registration| {
                registration.capture(
                    action,
                    &rendered,
                    self.calls,
                    ranges,
                    producers,
                    &mut remaining,
                )
            })
            .transpose()?;
        let mut operands = Vec::new();
        let mut spare_wrapper = 0;
        let link_args = self.request.link_args();
        let arguments = if link_args != 0 {
            let files = self
                .arguments
                .as_deref()
                .filter(|files| files.len() == link_args)
                .ok_or("rustc_family_arg_count")?;
            let range = self.calls.range(ranges, self.arg_call.ok_or(RANGE)?).ok_or(RANGE)?;
            Some((range, files))
        } else {
            None
        };
        let mut prefix_inputs = Vec::new();
        let tree_prefix = match self.request {
            FamilyRequest::Cli => Some((false, CLI_TREES as u8, CLI_SEARCH)),
            FamilyRequest::ExternTrees { env, count } => Some((env, count, 1)),
            FamilyRequest::MultiExtern { env, count, search, .. }
            | FamilyRequest::LinkArg { env, count, search, .. } => Some((env, count, usize::from(search))),
            _ => None,
        };
        let cargo_links = match self.request {
            FamilyRequest::CargoLinks { toml, trees, search, .. } => Some(
                if usize::from(search) > MAX_LINK_ROLES {
                    CargoPrefix::wide(toml, trees)
                } else {
                    CargoPrefix::new(toml, trees)
                },
            ),
            _ => None,
        };
        if let Some(layout) = cargo_links {
            operands = cargo_link_operands(
                action,
                observed,
                producers,
                layout,
                arguments.as_ref().ok_or(RANGE)?,
                &mut prefix_inputs,
                &mut remaining,
            )?;
        } else if let Some((env, count, search)) = tree_prefix {
            operands = extern_tree_operands(
                action,
                observed,
                producers,
                env,
                count,
                search,
                self.cli.as_ref().map(|registration| registration.manifest),
                arguments.as_ref(),
                &mut prefix_inputs,
                &mut remaining,
            )?;
        } else if !matches!(self.request, FamilyRequest::Raw | FamilyRequest::Bootstrap { .. }) {
            let cargo = matches!(self.request, FamilyRequest::Cargo { .. });
            let toml = matches!(self.request, FamilyRequest::Cargo { toml: true });
            let env_count = 1 + usize::from(toml);
            if cargo && !matches!(observed.segment_ends(), [1, end, ..] if *end == 19 + 2 * env_count)
            {
                return Err(RANGE);
            }
            let mut require =
                |file: &AnalysisArtifact| family_env_input(spawn.inputs(), file, &mut remaining);
            let env = env_file_words(action, observed, producers, |_, file| require(file))?;
            if env.len() != env_count {
                return Err("rustc_family_env_file_count");
            }
            operands
                .try_reserve_exact(if cargo { env_count + 6 } else { 1 })
                .map_err(|_| ROLE)?;
            operands.extend(
                env.into_iter()
                    .map(|(at, file)| (at, WrapperOperand::Env, file)),
            );
            if cargo {
                let range = self
                    .calls
                    .range(ranges, self.arg_call.ok_or(RANGE)?)
                    .ok_or(RANGE)?;
                if !toml && range != (3..9) {
                    return Err(RANGE);
                }
                let arguments = self
                    .arguments
                    .as_deref()
                    .filter(|files| files.len() == 3)
                    .ok_or("rustc_family_arg_count")?;
                let mut files = Vec::new();
                files.try_reserve_exact(3).map_err(|_| ROLE)?;
                for file in arguments {
                    let AnalysisArtifact::Derived { output, .. } = file else {
                        return Err(ROLE);
                    };
                    let (slot, _) = ArtifactSlot::resolve(producers, file)?;
                    if !slot.output.shares_backing_with(output) {
                        return Err(ROLE);
                    }
                    require(file)?;
                    files.push(slot);
                }
                verify_wrapper_words(observed, &range, &files)?;
                for (i, file) in files.into_iter().enumerate() {
                    operands.push(((range.start + 2 * i + 1) as u16, WrapperOperand::Arg, file));
                }
                let trees = tree_words(action, observed, producers, require);
                if trees.len() != 3 {
                    return Err("rustc_family_tree_count");
                }
                spare_wrapper = cargo_wrapper_spare(self.cargo_setup, observed.argv(), &trees);
                operands.extend(
                    trees
                        .into_iter()
                        .map(|(at, role, file)| (at, WrapperOperand::Tree(role), file)),
                );
            }
        }
        let (link, unused_extra) = match self.link {
            Some(probe) => {
                let (link, unused) = probe?.finish(
                    spawn, &rendered, self.calls, ranges, producers,
                    arguments.map(|(_, files)| {
                        let prefix = if let Some(layout) = cargo_links {
                            LinkPrefix::Cargo(layout, &prefix_inputs)
                        } else if let Some(cli) = &self.cli {
                            LinkPrefix::Cli(&prefix_inputs, [cli.root, &cli.files[0], &cli.files[1]])
                        } else {
                            LinkPrefix::Transitive(&prefix_inputs)
                        };
                        (files, prefix, &mut remaining)
                    }),
                )?;
                (Some(link), unused)
            }
            None => (None, spare_wrapper),
        };
        Ok(FamilyPaths {
            primary_has_plus,
            bootstrap,
            cli,
            unused_visits: [
                proof.unused_visits.checked_add(spare_donor).ok_or(ROLE)?,
                remaining,
                unused_files.checked_add(spare_files).ok_or(ROLE)?,
                unused_extra,
            ],
            link,
            donor,
            position: proof.positions[2],
            stdlib,
            operands,
        })
    }
}

const WRAPPER_LITERALS: [&str; 6] = [
    "--subst",
    "pwd=${pwd}",
    "--subst",
    "exec_root=${exec_root}",
    "--subst",
    "output_base=${output_base}",
];

// The local script always supplies an env File, with an optional TOML File
// before it. The transitive substitutions include the local directory and
// may also include extra scripts without link arguments. The final
// repeat of OUT_DIR is separate (rustc.bzl:288–292,1119–1149).
#[derive(Clone, Copy)]
struct CargoPrefix {
    envs: usize,
    trees: usize,
    wide: bool,
}

impl CargoPrefix {
    fn new(toml: bool, trees: u8) -> Self {
        Self {
            envs: 1 + usize::from(toml),
            trees: usize::from(trees),
            wide: false,
        }
    }

    fn wide(toml: bool, trees: u8) -> Self {
        Self {
            wide: true,
            ..Self::new(toml, trees)
        }
    }

    fn accepts(self, args: usize) -> bool {
        let upper = if self.wide { MAX_WIDE_TREES } else { args };
        (3..=MAX_FILES).contains(&args)
            && (!self.wide || self.envs == 1)
            && (args - 2..=upper).contains(&self.trees)
            && self.trees + 2 <= MAX_TREE_ROLES
    }
}

fn cargo_link_prefix(
    argv: &[String],
    end: usize,
    range: &Range<usize>,
    args: usize,
    layout: CargoPrefix,
) -> Result<usize, &'static str> {
    let start = 1 + 2 * layout.envs;
    if !layout.accepts(args) || range != &(start..start + 2 * args) {
        return Err(RANGE);
    }
    let out = range.end + WRAPPER_LITERALS.len() + 1;
    if end != out + 1 + 2 * (layout.trees + 1)
        || argv.get(end).is_none_or(|word| word != "--")
        || (1..start).step_by(2).any(|at| argv[at] != "--env-file")
        || range.clone().step_by(2).any(|at| argv[at] != "--arg-file")
        || argv[range.end..out - 1]
            .iter()
            .map(String::as_str)
            .ne(WRAPPER_LITERALS)
        || argv[out - 1] != "--out-dir"
        || (out + 1..end).step_by(2).any(|at| argv[at] != "--subst")
    {
        return Err(RANGE);
    }
    Ok(out)
}

fn cargo_link_path(path: &str, from_end: usize) -> bool {
    let suffix = match from_end {
        0 => ".linkflags",
        1 => ".flags",
        _ => ".linksearchpaths",
    };
    path.ends_with(suffix) && !path.contains(['\\', '\r', '\n'])
}

fn cargo_link_producers(
    layout: CargoPrefix,
    env: &[(u16, ArtifactSlot<'_>)],
    args: &[ArtifactSlot<'_>],
    out: &[(u16, TreeRole, ArtifactSlot<'_>)],
    trees: &[(u16, TreeRole, ArtifactSlot<'_>)],
    position: usize,
) -> bool {
    let [(at, TreeRole::OutDir, local)] = out else {
        return false;
    };
    let script = match (layout.envs, env) {
        (1, [(2, script)]) => script,
        (2, [(2, toml), (4, script)]) if toml.producer != local.producer => script,
        _ => return false,
    };
    if !layout.accepts(args.len())
        || trees.len() != layout.trees + 1
        || usize::from(*at) != position
        || script.producer != local.producer
        || args[args.len() - 3..]
            .iter()
            .any(|file| file.producer != local.producer)
    {
        return false;
    }
    let Some(((_, _, last), transitive)) = trees.split_last() else {
        return false;
    };
    // Every search producer, including the local script, must occur exactly
    // once in the independently ordered transitive substitutions.
    let search = &args[..args.len() - 2];
    let distinct = if layout.wide {
        indexed_arg_producers(search, transitive)
    } else {
        link_arg_producers(search, transitive)
            && !transitive.iter().enumerate().any(|(i, (_, _, tree))| {
                transitive[..i]
                    .iter()
                    .any(|(_, _, prior)| prior.producer == tree.producer)
            })
    };
    if last.producer != local.producer || !distinct {
        return false;
    }
    trees.iter().enumerate().all(|(i, (at, role, tree))| {
        *role == TreeRole::SubstDir
            && usize::from(*at) == position + 2 * (i + 1)
            && (tree.producer != local.producer || tree.output.shares_backing_with(local.output))
    })
}

fn cargo_link_operands<'p>(
    action: &ConfiguredAction,
    observed: &ObservedSpawnArguments<'_>,
    producers: &Producers<'p>,
    layout: CargoPrefix,
    (range, files): &(Range<usize>, &[AnalysisArtifact]),
    prefix_inputs: &mut Vec<AnalysisArtifact>,
    remaining: &mut usize,
) -> Result<Vec<(u16, WrapperOperand, ArtifactSlot<'p>)>, &'static str> {
    let spawn = action.spawn_spec().ok_or(SCOPE)?;
    let Some(RetainedCommandLineSegment::ArgsSnapshot(snapshot)) =
        spawn.command_line().segments().first()
    else {
        return Err(RANGE);
    };
    let calls = snapshot.recipe().calls();
    let argv = observed.argv();
    let [1, end, ..] = observed.segment_ends() else {
        return Err(RANGE);
    };
    let end = *end;
    let n = files.len();
    if calls.len() > 128 || argv.len() > MAX_WORDS || end >= argv.len() || !layout.accepts(n) {
        return Err(RANGE);
    }
    let retained = layout.envs + layout.trees + 2;
    // Pay both registration and range scans plus every retained File.
    // Small batches cover the two triangular checks and join with 2*n*n.
    // Wide ones can have additional transitive trees. Charge one slot and
    // insert per tree, then one removal per search argument.
    let join = if layout.wide {
        2 * layout.trees + n - 2
    } else {
        2 * n * n
    };
    super::rustc_contributors::debit(
        remaining,
        3 * calls.len() + 5 * end + join + 2 * retained,
    )?;
    let position = cargo_link_prefix(argv, end, range, n, layout)?;
    let mut slots = Vec::new();
    slots.try_reserve_exact(n).map_err(|_| ROLE)?;
    for (i, file) in files.iter().enumerate() {
        let AnalysisArtifact::Derived { output, .. } = file else {
            return Err(ROLE);
        };
        if output.kind() != ActionOutputKind::File || output.path().len() > MAX_PATH_BYTES {
            return Err(ROLE);
        }
        super::rustc_contributors::debit(remaining, 3 + 3 * output.path().len().div_ceil(64))?;
        let (slot, [_, raw]) = ArtifactSlot::resolve(producers, file)?;
        if raw == 0
            || !slot.output.shares_backing_with(output)
            || !cargo_link_path(output.path(), n - i - 1)
        {
            return Err(ROLE);
        }
        slots.push(slot);
    }
    verify_wrapper_words(observed, range, &slots)?;
    prefix_inputs
        .try_reserve_exact(retained)
        .map_err(|_| ROLE)?;
    let mut retain = |file: &AnalysisArtifact, family: &str, primary: bool| {
        let AnalysisArtifact::Derived { owner, output } = file else {
            return Err(ROLE);
        };
        if prefix_inputs.len() >= retained {
            return Err(ROLE);
        }
        super::rustc_contributors::debit(remaining, 4 + 5 * output.path().len().div_ceil(64))?;
        let producer = producers.get(&(owner.clone(), output)).ok_or(ROLE)?;
        if (producer.slot == 0) != primary
            || !producer
                .declaration
                .spawn_spec()
                .is_some_and(|s| s.mnemonic() == family)
        {
            return Err(ROLE);
        }
        prefix_inputs.push(file.clone());
        Ok(())
    };
    let mut env_count = 0;
    let env = env_file_words(action, observed, producers, |_, file| {
        env_count += 1;
        match (layout.envs, env_count) {
            (2, 1) => retain(file, "ExtractCargoTomlEnvVars", true),
            (1, 1) | (2, 2) => retain(file, "CargoBuildScriptRun", false),
            _ => Err(ROLE),
        }
    })?;
    if env.len() != layout.envs
        || !env.last().is_some_and(|(_, script)| {
            let path = script.output.path();
            path.ends_with(".env") && !path.contains(['\\', '\r', '\n'])
        })
    {
        return Err(ROLE);
    }
    let mut directory = |file: &AnalysisArtifact| retain(file, "CargoBuildScriptRun", true);
    let trees = tree_word_group(
        calls,
        argv,
        end,
        TreeRole::SubstDir,
        None,
        producers,
        &mut directory,
    )?;
    let out = tree_word_group(
        calls,
        argv,
        end,
        TreeRole::OutDir,
        None,
        producers,
        &mut directory,
    )?;
    if prefix_inputs.len() != retained
        || !cargo_link_producers(layout, &env, &slots, &out, &trees, position)
    {
        return Err("rustc_family_cargo_links");
    }
    // The last substitution and OUT_DIR are now proven references to the
    // same declaration as one transitive directory. Only membership is
    // shared. Every occurrence stays in the ordered operand proof.
    prefix_inputs.truncate(layout.envs + layout.trees);
    let mut operands = Vec::new();
    operands.try_reserve_exact(n + retained).map_err(|_| ROLE)?;
    operands.extend(
        env.into_iter()
            .map(|(at, file)| (at, WrapperOperand::Env, file)),
    );
    operands.extend(
        slots
            .into_iter()
            .enumerate()
            .map(|(i, file)| ((range.start + 1 + 2 * i) as u16, WrapperOperand::Arg, file)),
    );
    operands.extend(
        out.into_iter()
            .chain(trees)
            .map(|(at, role, file)| (at, WrapperOperand::Tree(role), file)),
    );
    Ok(operands)
}

#[test]
fn cargo_links_require_one_full_argument_range_and_the_exact_prefix() {
    let request = |toml, trees, args, direct, search| FamilyRequest::CargoLinks {
        toml,
        trees,
        args,
        direct,
        search,
    };
    for (toml, trees, n, direct, search) in [
        (true, 1, 3, 1, 1),
        (true, 5, 7, 7, 16),
        (true, 30, 32, 64, 64),
        (false, 1, 3, 1, 1),
        (false, 6, 7, 7, 16),
        (true, 32, 32, 64, 64),
    ] {
        let row = request(toml, trees, n, direct, search);
        let layout = CargoPrefix::new(toml, trees);
        assert_eq!(row.link_counts(), Ok(Some([direct.into(), search.into()])));
        assert_eq!(row.input_visits(), CARGO_INPUT_VISITS);
        assert_eq!(row.link_visits(), MULTI_EXTERN_VISITS);
        let n = usize::from(n);
        let mut words = vec!["wrapper".to_owned()];
        if toml {
            words.extend(["--env-file", "toml"].map(str::to_owned));
        }
        words.extend(["--env-file", "local.env"].map(str::to_owned));
        let start = words.len();
        for i in 0..n {
            let path = match n - i {
                1 => "local.linkflags".to_owned(),
                2 => "local.flags".to_owned(),
                _ => format!("{i}.linksearchpaths"),
            };
            assert!(cargo_link_path(&path, n - i - 1));
            words.extend(["--arg-file".to_owned(), path]);
        }
        let range = start..words.len();
        words.extend(WRAPPER_LITERALS.map(str::to_owned));
        words.extend(["--out-dir", "local"].map(str::to_owned));
        let out = words.len() - 1;
        for i in 0..=trees {
            let name = if i == 0 || i == trees {
                "local".to_owned()
            } else {
                i.to_string()
            };
            words.extend(["--subst".to_owned(), format!("{name}={name}")]);
        }
        let end = words.len();
        words.push("--".to_owned());
        let check = |words: &[String], end, range: &Range<usize>| {
            cargo_link_prefix(words, end, range, n, layout)
        };
        assert_eq!(check(&words, end, &range), Ok(out));
        assert!(check(&words, end, &(start - 2..range.end)).is_err());
        assert!(check(&words, end, &(start..range.end - 2)).is_err());
        assert!(check(&words, end - 2, &range).is_err());
        assert!(cargo_link_prefix(&words, end, &range, n, CargoPrefix::new(!toml, trees)).is_err());
        assert!(
            cargo_link_prefix(&words, end, &range, n, CargoPrefix::new(toml, trees + 1)).is_err()
        );
        for at in [
            1,
            3,
            5,
            range.end - 2,
            range.end + 1,
            out - 1,
            out + 1,
            end - 2,
            end,
        ] {
            let mut wrong = words.clone();
            wrong[at] = "--wrong".to_owned();
            assert!(check(&wrong, end, &range).is_err());
        }
    }
    for bad in [
        request(true, 1, 2, 1, 1),
        request(true, 31, 33, 1, 1),
        request(true, 1, 3, 0, 1),
        request(true, 1, 3, 2, 1),
        request(true, 1, 3, 1, 65),
        request(false, 1, 4, 1, 1),
        request(true, 4, 3, 1, 1),
    ] {
        assert!(bad.link_counts().is_err());
    }
    assert!(!cargo_link_path("local.flags", 0));
    assert!(!cargo_link_path("local.linkflags", 1));
    assert!(!cargo_link_path("local.flags", 2));
    assert!(!cargo_link_path("local\n.linkflags", 0));
}

#[test]
fn cargo_links_bind_only_the_repeated_local_primary_and_its_cooutputs() {
    let root = crate::runtime::configured_output::test_root();
    let tree = |name| ActionOutput::new(root.clone(), name, ActionOutputKind::Directory);
    let dirs = ["dep1", "dep2", "local", "macro1", "macro2", "macro3"].map(tree);
    let same_spelling = tree("local");
    let file = ActionOutput::new(root, "flag", ActionOutputKind::File);
    let slot = |producer| ArtifactSlot {
        producer,
        output: &file,
    };
    let env = [(2, slot(0)), (4, slot(3))];
    let args = [1, 2, 3, 3, 3].map(slot);
    let dir = |producer: usize| ArtifactSlot {
        producer,
        output: &dirs[producer - 1],
    };
    let out = [(22, TreeRole::OutDir, dir(3))];
    let subst = |ids: [usize; 4]| {
        [0, 1, 2, 3].map(|i| (24 + 2 * i as u16, TreeRole::SubstDir, dir(ids[i])))
    };
    let trees = subst([2, 3, 1, 3]);
    let layout = CargoPrefix::new(true, 3);
    assert!(cargo_link_producers(layout, &env, &args, &out, &trees, 22));
    for wrong in [[2, 1, 1, 3], [2, 3, 3, 3], [2, 3, 1, 2]] {
        assert!(!cargo_link_producers(
            layout,
            &env,
            &args,
            &out,
            &subst(wrong),
            22
        ));
    }
    for wrong in [
        [2, 2, 3, 3, 3],
        [1, 3, 3, 3, 3],
        [1, 2, 1, 3, 3],
        [1, 2, 3, 1, 3],
        [1, 2, 3, 3, 2],
    ] {
        assert!(!cargo_link_producers(
            layout,
            &env,
            &wrong.map(slot),
            &out,
            &trees,
            22
        ));
    }
    let foreign = [(2, slot(0)), (4, slot(1))];
    assert!(!cargo_link_producers(
        layout, &foreign, &args, &out, &trees, 22
    ));
    for index in [1, 3] {
        let mut wrong = subst([2, 3, 1, 3]);
        wrong[index].2.output = &same_spelling;
        assert!(!cargo_link_producers(layout, &env, &args, &out, &wrong, 22));
    }
    let extra = |ids: [usize; 6]| {
        let trees =
            [0, 1, 2, 3, 4, 5].map(|i| (24 + 2 * i as u16, TreeRole::SubstDir, dir(ids[i])));
        cargo_link_producers(CargoPrefix::new(true, 5), &env, &args, &out, &trees, 22)
    };
    assert!(extra([4, 2, 3, 5, 1, 3]));
    let expanded = |ids: [usize; 7]| {
        let mut at = 20;
        let trees = ids.map(|id| {
            at += 2;
            (at, TreeRole::SubstDir, dir(id))
        });
        cargo_link_producers(
            CargoPrefix::wide(false, 6),
            &[(2, slot(3))],
            &args,
            &[(20, TreeRole::OutDir, dir(3))],
            &trees,
            20,
        )
    };
    assert!(expanded([6, 3, 4, 1, 2, 5, 3]));
    assert!(!expanded([6, 3, 4, 1, 2, 6, 3]));
    assert!(!expanded([6, 3, 4, 1, 2, 5, 2]));
    assert!(!extra([4, 2, 3, 4, 1, 3])); // repeated non-search tree
    assert!(!extra([4, 2, 3, 5, 6, 3])); // missing search producer
    let script = |producer| {
        let ids = [2, 4, 3, 1, 3];
        let trees = [0, 1, 2, 3, 4].map(|i| (22 + 2 * i as u16, TreeRole::SubstDir, dir(ids[i])));
        cargo_link_producers(
            CargoPrefix::new(false, 4),
            &[(2, slot(producer))],
            &args,
            &[(20, TreeRole::OutDir, dir(3))],
            &trees,
            20,
        )
    };
    assert!(script(3));
    assert!(!script(1));
}

// Pinned rustc.bzl adds the three literals before the transitive build
// script substitutions. The argument Files follow the optional environment
// File in one AddAll. Return the first directory operand.
fn extern_tree_prefix(
    argv: &[String],
    end: usize,
    env: bool,
    count: usize,
    args: usize,
    search: usize,
) -> Result<usize, &'static str> {
    let cli = search == CLI_SEARCH;
    if cli {
        if env || args != CLI_ARGS || count != CLI_TREES {
            return Err(RANGE);
        }
    } else if search > MAX_WIDE_SEARCH {
        if env || !long_link_batch(search, args, count) {
            return Err(RANGE);
        }
    } else if args > MAX_FILES || args > count || (args == 1 && !env && count != 1) {
        return Err(RANGE);
    }
    let argument_start = 1 + 2 * usize::from(env);
    let start = argument_start + 2 * args;
    let first = start + WRAPPER_LITERALS.len() + 1;
    let first_tree = first + 2 * usize::from(cli);
    if count > MAX_TREE_ROLES
        || end != first_tree - 1 + 2 * count
        || argv.get(end).is_none_or(|word| word != "--")
        || (env && argv[1] != "--env-file")
        || (argument_start..start)
            .step_by(2)
            .any(|at| argv[at] != "--arg-file")
        || argv[start..first - 1]
            .iter()
            .map(String::as_str)
            .ne(WRAPPER_LITERALS)
        || (first..end).step_by(2).any(|at| argv[at - 1] != "--subst")
    {
        return Err(RANGE);
    }
    Ok(first_tree)
}

fn extern_tree_operands<'p>(
    action: &ConfiguredAction,
    observed: &ObservedSpawnArguments<'_>,
    producers: &Producers<'p>,
    env: bool,
    count: u8,
    search: usize,
    manifest: Option<usize>,
    arguments: Option<&(Range<usize>, &[AnalysisArtifact])>,
    prefix_inputs: &mut Vec<AnalysisArtifact>,
    remaining: &mut usize,
) -> Result<Vec<(u16, WrapperOperand, ArtifactSlot<'p>)>, &'static str> {
    let spawn = action.spawn_spec().ok_or(SCOPE)?;
    let Some(RetainedCommandLineSegment::ArgsSnapshot(snapshot)) =
        spawn.command_line().segments().first()
    else {
        return Err(RANGE);
    };
    let calls = snapshot.recipe().calls();
    let argv = observed.argv();
    let [1, end, ..] = observed.segment_ends() else {
        return Err(RANGE);
    };
    let end = *end;
    if calls.len() > 128
        || argv.len() > MAX_WORDS
        || end >= argv.len()
        || (search == CLI_SEARCH) != manifest.is_some()
    {
        return Err(RANGE);
    }
    let count = usize::from(count);
    let wide = search > MAX_LINK_ROLES;
    // Share the input allowance across both registration scans, the prefix
    // and position checks, the bounded distinctness check and all Files.
    let args = arguments.map_or(0, |(_, files)| files.len());
    let join = if wide {
        2 * count + args
    } else {
        count * count
    };
    super::rustc_contributors::debit(remaining, 2 * calls.len() + 3 * end + join)?;
    let first = extern_tree_prefix(argv, end, env, count, args, search)?;
    let mut slots = Vec::new();
    if let Some((range, files)) = arguments {
        // One range scan. Pay for each additional producer search and
        // comparisons against all earlier argument producers.
        let additional = args.checked_sub(1).ok_or(ROLE)?;
        let extra = if wide { 0 } else { additional * count + args * additional / 2 };
        super::rustc_contributors::debit(remaining, end + extra)?;
        slots.try_reserve_exact(args).map_err(|_| ROLE)?;
        for file in *files {
            let AnalysisArtifact::Derived { output, .. } = file else {
                return Err(ROLE);
            };
            if output.kind() != ActionOutputKind::File || output.path().len() > MAX_PATH_BYTES {
                return Err("rustc_family_link_arg");
            }
            super::rustc_contributors::debit(remaining, 3 + 3 * output.path().len().div_ceil(64))?;
            if !link_arg_path(range, env, args, output.path()) {
                return Err("rustc_family_link_arg");
            }
            let (slot, [_, raw_slot]) = ArtifactSlot::resolve(producers, file)?;
            if raw_slot == 0 || !slot.output.shares_backing_with(output) {
                return Err(ROLE);
            }
            slots.push(slot);
        }
        verify_wrapper_words(observed, range, &slots)?;
    }
    // Larger wrappers can repeat the same input traversal once per tree.
    // Hold the exact File handles until the one charged search/argument walk.
    let batch = args > 2;
    let prefix_count = usize::from(env) + count;
    if batch {
        super::rustc_contributors::debit(remaining, 2 * prefix_count)?;
        prefix_inputs
            .try_reserve_exact(prefix_count)
            .map_err(|_| ROLE)?;
    }
    let mut require = |file: &AnalysisArtifact, family: &str| {
        let AnalysisArtifact::Derived { owner, output } = file else {
            return Err(ROLE);
        };
        super::rustc_contributors::debit(remaining, 4 + 5 * output.path().len().div_ceil(64))?;
        let producer = producers.get(&(owner.clone(), output)).ok_or(ROLE)?;
        if producer.slot != 0
            || !producer
                .declaration
                .spawn_spec()
                .is_some_and(|spec| spec.mnemonic() == family)
        {
            return Err(ROLE);
        }
        if batch {
            if prefix_inputs.len() == prefix_count {
                return Err(ROLE);
            }
            prefix_inputs.push(file.clone());
            Ok(())
        } else {
            family_env_input(spawn.inputs(), file, remaining)
        }
    };
    let mut operands = Vec::new();
    operands
        .try_reserve_exact(usize::from(env) + count + args)
        .map_err(|_| ROLE)?;
    if env {
        let files = env_file_words(action, observed, producers, |_, file| {
            require(file, "ExtractCargoTomlEnvVars")
        })?;
        let mut files = files.into_iter();
        let (Some((2, file)), None) = (files.next(), files.next()) else {
            return Err(ROLE);
        };
        operands.push((2, WrapperOperand::Env, file));
    }
    let trees = tree_word_group(
        calls,
        argv,
        end,
        TreeRole::SubstDir,
        manifest,
        producers,
        &mut |file| require(file, "CargoBuildScriptRun"),
    )?;
    if trees.len() != count || (batch && prefix_inputs.len() != prefix_count) {
        return Err("rustc_family_tree_count");
    }
    // Every directory was checked as the primary of its producer, so an
    // ordinal comparison suffices to reject a repeated typed output.
    for (i, (at, _, file)) in trees.iter().enumerate() {
        if usize::from(*at) != first + 2 * i
            || !wide && trees[..i].iter().any(|(_, _, other)| file.producer == other.producer)
        {
            return Err(ROLE);
        }
    }
    let distinct = if wide {
        indexed_arg_producers(&slots, &trees)
    } else {
        link_arg_producers(&slots, &trees)
    };
    if !distinct {
        return Err("rustc_family_link_arg_producer");
    }
    for (i, slot) in slots.into_iter().enumerate() {
        let at = 2 * (1 + usize::from(env) + i);
        operands.push((at as u16, WrapperOperand::Arg, slot));
    }
    operands.extend(
        trees
            .into_iter()
            .map(|(at, role, file)| (at, WrapperOperand::Tree(role), file)),
    );
    Ok(operands)
}

// Callers prepay a slot and insertion per primary tree and one removal
// per nonprimary argument. Extra transitive trees need no argument.
fn indexed_arg_producers(
    slots: &[ArtifactSlot<'_>],
    trees: &[(u16, TreeRole, ArtifactSlot<'_>)],
) -> bool {
    let mut pending = std::collections::HashSet::new();
    pending.try_reserve(trees.len()).is_ok()
        && trees
            .iter()
            .all(|(_, _, tree)| pending.insert(tree.producer))
        && slots.iter().all(|file| pending.remove(&file.producer))
}

// The trees are already distinct primary directories of Cargo actions.
// Their order can differ from the argument Files and include other actions.
fn link_arg_producers(
    slots: &[ArtifactSlot<'_>],
    trees: &[(u16, TreeRole, ArtifactSlot<'_>)],
) -> bool {
    slots.iter().enumerate().all(|(i, slot)| {
        !slots[..i]
            .iter()
            .any(|prior| prior.producer == slot.producer)
            && trees
                .iter()
                .any(|(_, _, tree)| tree.producer == slot.producer)
    })
}

fn link_arg_path(range: &Range<usize>, env: bool, args: usize, path: &str) -> bool {
    let start = 1 + 2 * usize::from(env);
    range == &(start..start + 2 * args)
        && path.ends_with(".linksearchpaths")
        && !path.contains(['\\', '\r', '\n'])
}

#[test]
fn link_arg_requires_the_registered_pair_and_exact_tree_prefix() {
    let argv = [
        "wrapper", "--env-file", "env", "--arg-file", "a.linksearchpaths",
        "--subst", "pwd=${pwd}", "--subst", "exec_root=${exec_root}",
        "--subst", "output_base=${output_base}", "--subst", "b=b",
        "--subst", "a=a", "--", "rustc",
    ].map(str::to_owned);
    assert_eq!(extern_tree_prefix(&argv, 15, true, 2, 1, 1), Ok(12));
    assert!(extern_tree_prefix(&argv, 15, true, 2, 0, 1).is_err());
    assert!(extern_tree_prefix(&argv, 15, true, 1, 1, 1).is_err());
    assert!(extern_tree_prefix(&argv, 15, false, 3, 1, 1).is_err());
    for at in [1, 3, 5, 7, 9, 11, 13, 15] {
        let mut changed = argv.clone();
        changed[at] = "--out-dir".to_owned();
        assert!(extern_tree_prefix(&changed, 15, true, 2, 1, 1).is_err());
    }
    assert!(link_arg_path(&(3..5), true, 1, &argv[4]));
    assert!(!link_arg_path(&(1..3), true, 1, &argv[4]));
    assert!(!link_arg_path(&(3..7), true, 1, &argv[4]));
    for path in ["a.flags", "a.linksearchpaths.more", "a\\b.linksearchpaths",
                 "a\r.linksearchpaths", "a\n.linksearchpaths"] {
        assert!(!link_arg_path(&(3..5), true, 1, path));
    }
    let request = |count, direct, search| FamilyRequest::LinkArg {
        env: true,
        args: 1,
        count,
        direct,
        search,
    };
    assert_eq!(request(1, 1, 1).link_counts(), Ok(Some([1, 1])));
    assert_eq!(request(4, 12, 23).link_counts(), Ok(Some([12, 23])));
    assert_eq!(request(64, 64, 64).link_counts(), Ok(Some([64, 64])));
    for bad in [request(0, 1, 1), request(1, 0, 1), request(1, 2, 1),
                request(65, 1, 1), request(1, 1, 65)] {
        assert!(bad.link_counts().is_err());
    }
    let args = request(1, 1, 1);
    assert_eq!(args.unused([0, CARGO_INPUT_VISITS, 0, MULTI_EXTERN_VISITS]),
               Some(CARGO_INPUT_VISITS + MULTI_EXTERN_VISITS));
    assert_eq!(args.unused([0, CARGO_INPUT_VISITS + 1, 0, 0]), None);
}

#[test]
fn link_arg_without_env_requires_one_tree_and_the_first_registered_pair() {
    let request = |count| FamilyRequest::LinkArg {
        env: false,
        args: 1,
        count,
        direct: 3,
        search: 4,
    };
    assert_eq!(request(1).link_counts(), Ok(Some([3, 4])));
    assert_eq!(request(1).input_visits(), CARGO_INPUT_VISITS);
    assert_eq!(request(1).link_visits(), MULTI_EXTERN_VISITS);
    for count in [0, 2, 64] {
        assert!(request(count).link_counts().is_err());
    }
    let mut words = ["wrapper", "--arg-file", "dep.linksearchpaths"]
        .map(str::to_owned)
        .to_vec();
    words.extend(WRAPPER_LITERALS.map(str::to_owned));
    words.extend(["--subst", "dep=dep", "--", "rustc"].map(str::to_owned));
    assert_eq!(extern_tree_prefix(&words, 11, false, 1, 1, 1), Ok(10));
    assert!(link_arg_path(&(1..3), false, 1, &words[2]));
    assert!(!link_arg_path(&(3..5), false, 1, &words[2]));
    for at in [1, 3, 4, 9, 11] {
        let mut wrong = words.clone();
        wrong[at] = "--env-file".to_owned();
        assert!(extern_tree_prefix(&wrong, 11, false, 1, 1, 1).is_err());
    }
    words.splice(11..11, ["--subst", "other=other"].map(str::to_owned));
    assert!(extern_tree_prefix(&words, 13, false, 2, 1, 1).is_err());
}

#[test]
fn link_arg_double_prefix_with_and_without_env() {
    let request = |env, args, count| FamilyRequest::LinkArg {
        env,
        args,
        count,
        direct: 1,
        search: 1,
    };
    let single = request(true, 1, 1);
    for env in [false, true] {
        for count in [2, 64] {
            let double = request(env, 2, count);
            assert_eq!(double.link_counts(), Ok(Some([1, 1])));
            assert_eq!(double.quote(), single.quote());
        }
        for (args, count) in [(0, 2), (2, 1), (2, 65), (3, 2), (33, 64)] {
            assert!(request(env, args, count).link_counts().is_err());
        }
        let mut argv = vec!["wrapper".to_owned()];
        if env {
            argv.extend(["--env-file", "env"].map(str::to_owned));
        }
        let start = argv.len();
        argv.extend(
            [
                "--arg-file",
                "b.linksearchpaths",
                "--arg-file",
                "a.linksearchpaths",
                "--subst",
                "pwd=${pwd}",
                "--subst",
                "exec_root=${exec_root}",
                "--subst",
                "output_base=${output_base}",
                "--subst",
                "a=a",
                "--subst",
                "x=x",
                "--subst",
                "b=b",
                "--",
                "rustc",
            ]
            .map(str::to_owned),
        );
        let end = argv.len() - 2;
        let first = if env { 14 } else { 12 };
        assert_eq!(extern_tree_prefix(&argv, end, env, 3, 2, 1), Ok(first));
        assert!(extern_tree_prefix(&argv, end, !env, 3, 2, 1).is_err());
        assert!(extern_tree_prefix(&argv, end, env, 3, 1, 1).is_err());
        assert!(link_arg_path(&(start..start + 4), env, 2, &argv[start + 3]));
        assert!(!link_arg_path(
            &(start..start + 2),
            env,
            2,
            &argv[start + 1]
        ));
        assert!(!link_arg_path(
            &(start..start + 4),
            !env,
            2,
            &argv[start + 3]
        ));
        for at in [start, start + 2, start + 4, first - 1, end - 2] {
            let mut wrong = argv.clone();
            wrong[at] = "--out-dir".to_owned();
            assert!(extern_tree_prefix(&wrong, end, env, 3, 2, 1).is_err());
        }
    }
    assert!(request(false, 1, 2).link_counts().is_err());
}

#[test]
fn link_arg_double_binds_distinct_nonadjacent_tree_producers() {
    let root = crate::runtime::configured_output::test_root();
    let file = ActionOutput::new(root.clone(), "a.linksearchpaths", ActionOutputKind::File);
    let tree = ActionOutput::new(root, "out", ActionOutputKind::Directory);
    let arg = |producer| ArtifactSlot {
        producer,
        output: &file,
    };
    let dirs = [1, 2, 3, 4].map(|producer| {
        (
            10 + 2 * producer as u16,
            TreeRole::SubstDir,
            ArtifactSlot {
                producer,
                output: &tree,
            },
        )
    });
    assert!(link_arg_producers(&[arg(4), arg(1)], &dirs));
    assert!(link_arg_producers(&[arg(1), arg(3)], &dirs));
    assert!(!link_arg_producers(&[arg(1), arg(1)], &dirs));
    assert!(!link_arg_producers(&[arg(1), arg(5)], &dirs));
    assert!(!link_arg_producers(&[arg(5), arg(2)], &dirs));
    assert!(link_arg_producers(&[arg(4), arg(2), arg(3)], &dirs));
    assert!(!link_arg_producers(&[arg(4), arg(2), arg(4)], &dirs));
    assert!(!link_arg_producers(&[arg(4), arg(2), arg(5)], &dirs));
    assert!(indexed_arg_producers(&[arg(4), arg(2), arg(3)], &dirs));
    assert!(!indexed_arg_producers(&[arg(4), arg(2), arg(4)], &dirs));
    assert!(!indexed_arg_producers(&[arg(4), arg(2), arg(5)], &dirs));
}

#[test]
fn link_arg_many_preserves_file_and_tree_limits_and_prefix() {
    for env in [false, true] {
        for (args, trees) in [(3, 3), (7, 11), (32, 64), (33, 64), (32, 31), (32, 65), (39, 51)] {
            let request = FamilyRequest::LinkArg {
                env,
                args,
                count: trees,
                direct: 19,
                search: 30,
            };
            let allowed = matches!((args, trees), (3, 3) | (7, 11) | (32, 64));
            assert_eq!(request.link_counts().is_ok(), allowed);
            assert_eq!(request.input_visits(), CARGO_INPUT_VISITS);
            assert_eq!(request.link_visits(), MULTI_EXTERN_VISITS);
            let mut words = vec!["wrapper".to_owned()];
            if env {
                words.extend(["--env-file", "env"].map(str::to_owned));
            }
            for i in 0..args {
                words.extend(["--arg-file".to_owned(), format!("{i}.linksearchpaths")]);
            }
            let last_flag = words.len() - 2;
            words.extend(
                [
                    "--subst",
                    "pwd=${pwd}",
                    "--subst",
                    "exec_root=${exec_root}",
                    "--subst",
                    "output_base=${output_base}",
                ]
                .map(str::to_owned),
            );
            let first = words.len() + 1;
            for i in 0..trees {
                words.extend(["--subst".to_owned(), format!("{i}={i}")]);
            }
            let end = words.len();
            words.push("--".to_owned());
            let check =
                |argv: &[String]| extern_tree_prefix(argv, end, env, trees.into(), args.into(), 30);
            let result = check(&words);
            assert_eq!(result.is_ok(), allowed);
            let long = |argv: &[String]| extern_tree_prefix(argv, end, env, trees.into(), args.into(), 283);
            let long_allowed = !env && matches!(args, 33 | 39);
            assert_eq!(long(&words).is_ok(), long_allowed);
            if long_allowed {
                assert_eq!(long(&words), Ok(first));
                words[last_flag] = "--env-file".to_owned();
                assert!(long(&words).is_err());
            }
            if allowed {
                assert_eq!(result, Ok(first));
                words[last_flag] = "--env-file".to_owned();
                assert!(check(&words).is_err());
            }
        }
    }
}

#[test]
fn extern_tree_wrapper_requires_the_full_ordered_substitution_prefix() {
    let argv = [
        "wrapper", "--env-file", "env", "--subst", "pwd=${pwd}", "--subst",
        "exec_root=${exec_root}", "--subst", "output_base=${output_base}",
        "--subst", "a=a", "--subst", "b=b", "--", "rustc",
    ].map(str::to_owned);
    assert_eq!(extern_tree_prefix(&argv, 13, true, 2, 0, 1), Ok(10));
    assert!(extern_tree_prefix(&argv, 13, false, 2, 0, 1).is_err());
    assert!(extern_tree_prefix(&argv, 13, true, 1, 0, 1).is_err());
    assert!(extern_tree_prefix(&argv[..13], 13, true, 2, 0, 1).is_err());
    for (position, wrong) in [(1, "--arg-file"), (4, "pwd=bad"), (9, "--out-dir"), (11, "--arg-file")] {
        let mut changed = argv.clone();
        changed[position] = wrong.to_owned();
        assert!(extern_tree_prefix(&changed, 13, true, 2, 0, 1).is_err());
    }
    let mut no_env = argv.to_vec();
    no_env.drain(1..3);
    assert_eq!(extern_tree_prefix(&no_env, 11, false, 2, 0, 1), Ok(8));
    for count in [0, 1, 64, 65] {
        let mut words = no_env[..7].to_vec();
        for i in 0..count {
            words.push("--subst".to_owned());
            words.push(format!("tree{i}=tree{i}"));
        }
        let end = words.len();
        words.push("--".to_owned());
        let request = FamilyRequest::ExternTrees { env: false, count: count as u8 };
        let accepted =
            request.link_counts().is_ok() && extern_tree_prefix(&words, end, false, count, 0, 1).is_ok();
        assert_eq!(accepted, matches!(count, 0 | 1 | 64));
    }
    let empty = |env| FamilyRequest::ExternTrees { env, count: 0 };
    assert!(empty(true).link_counts().is_err());
    assert_eq!(empty(false).quote(), FamilyRequest::SingleExtern.quote());
    assert!(TreeRole::SubstDir.matches("a", "a=a"));
    assert!(!TreeRole::SubstDir.matches("a", "b=a"));
    assert!(!TreeRole::SubstDir.matches("a", "a=b"));
}

#[test]
fn wide_link_arguments_stay_within_the_two_original_windows() {
    let ordinary = |args, count, direct, search| FamilyRequest::LinkArg {
        env: true,
        args,
        count,
        direct,
        search,
    };
    let cargo = |toml, trees, search| FamilyRequest::CargoLinks {
        toml,
        args: 32,
        trees,
        direct: 31,
        search,
    };
    let request = ordinary(32, 43, 31, 213);
    assert_eq!(request.link_counts(), Ok(Some([31, 213])));
    assert_eq!(request.quote(), 53_248);
    assert_eq!(ordinary(3, 64, 32, 65).link_counts(), Ok(Some([32, 65])));
    assert_eq!(cargo(false, 36, 213).link_counts(), Ok(Some([31, 213])));
    for bad in [
        ordinary(2, 43, 31, 213),
        ordinary(33, 43, 31, 213),
        ordinary(32, 31, 31, 213),
        ordinary(32, 65, 31, 213),
        ordinary(32, 43, 33, 213),
        ordinary(32, 43, 31, 214),
        cargo(false, 29, 213),
        cargo(false, 37, 213),
        cargo(true, 32, 65),
        cargo(false, 36, 64),
    ] {
        assert!(bad.link_counts().is_err());
    }
    assert_eq!(request.unused([0, 16_384, 0, 24_576]), Some(40_960));
    assert_eq!(request.unused([0, 16_385, 0, 0]), None);
    assert_eq!(request.unused([0, 0, 0, 24_577]), None);
}

#[test]
fn cli_manifest_and_generated_root_require_the_two_selected_ranges() {
    let mut argv = vec!["wrapper".to_owned()];
    for i in 0..39 {
        argv.extend(["--arg-file".to_owned(), format!("{i}.linksearchpaths")]);
    }
    argv.extend(WRAPPER_LITERALS.map(str::to_owned));
    argv.extend(["--subst", "cargo_manifest_dir=bin/app"].map(str::to_owned));
    for i in 0..51 {
        argv.extend(["--subst".to_owned(), format!("{i}={i}")]);
    }
    argv.extend(["--", "rustc", "bin/app/bootstrap_main.rs"].map(str::to_owned));
    assert_eq!(FamilyRequest::Cli.link_counts(), Ok(Some([1, 284])));
    assert_eq!(FamilyRequest::Cli.input_visits(), CARGO_INPUT_VISITS);
    assert_eq!(FamilyRequest::Cli.link_visits(), MULTI_EXTERN_VISITS);
    assert_eq!(extern_tree_prefix(&argv, 189, false, 51, 39, 284), Ok(88));
    for (env, trees, args, search) in [
        (true, 51, 39, 284),
        (false, 52, 38, 284),
        (false, 51, 39, 283),
        (false, 51, 39, 285),
    ] {
        assert!(extern_tree_prefix(&argv, 189, env, trees, args, search).is_err());
    }
    let exact = |words: &[String]| cli_ranges(words, "bin/app/slug", 85..87, 191..192, 0..1);
    assert!(exact(&argv));
    for (manifest, root, lines) in [
        (86..87, 191..192, 0..1),
        (85..87, 191..193, 0..1),
        (85..87, 191..192, 1..2),
    ] {
        assert!(!cli_ranges(&argv, "bin/app/slug", manifest, root, lines));
    }
    argv[86].push('/');
    assert!(!exact(&argv));
    argv[86].pop();
    argv[85] = "--arg-file".into();
    assert!(!exact(&argv));
    assert!(extern_tree_prefix(&argv, 189, false, 51, 39, 284).is_err());
}

#[test]
fn long_link_arguments_require_the_envless_transitive_shape() {
    let request = |env, args, count, direct, search| FamilyRequest::LinkArg {
        env,
        args,
        count,
        direct,
        search,
    };
    for (args, trees, direct, search) in [(33, 33, 1, 214), (37, 49, 1, 248), (39, 51, 43, 283)] {
        let case = request(false, args, trees, direct, search);
        assert_eq!(
            case.link_counts(),
            Ok(Some([usize::from(direct), usize::from(search)]))
        );
        assert_eq!(case.quote(), 53_248);
        assert_eq!(case.unused([0, 16_384, 0, 24_576]), Some(40_960));
    }
    for bad in [
        request(true, 39, 51, 43, 283),
        request(false, 32, 51, 1, 214),
        request(false, 40, 51, 1, 283),
        request(false, 39, 38, 1, 283),
        request(false, 39, 65, 1, 283),
        request(false, 39, 51, 0, 283),
        request(false, 39, 51, 44, 283),
        request(false, 39, 51, 1, 213),
        request(false, 39, 51, 1, 284),
        FamilyRequest::MultiExtern {
            env: false,
            count: 51,
            direct: 1,
            search: 283,
        },
        FamilyRequest::CargoLinks {
            toml: false,
            args: 32,
            trees: 36,
            direct: 1,
            search: 214,
        },
    ] {
        assert!(bad.link_counts().is_err());
    }
}

#[test]
fn multi_extern_counts_charge_literal_prefix_and_bound_both_batches() {
    let request = |direct, search, count| FamilyRequest::MultiExtern {
        env: false, count, direct, search,
    };
    assert_eq!(request(1, 2, 0).link_counts(), Ok(Some([1, 2])));
    assert_eq!(request(64, 64, 64).link_counts(), Ok(Some([64, 64])));
    for bad in [request(0, 2, 0), request(1, 1, 0), request(3, 2, 0),
                request(1, 65, 0), request(1, 2, 65)] {
        assert!(bad.link_counts().is_err());
    }
    let bare = request(1, 2, 0);
    let argv = [
        "wrapper", "--subst", "pwd=${pwd}", "--subst", "exec_root=${exec_root}",
        "--subst", "output_base=${output_base}", "--", "rustc",
    ].map(str::to_owned);
    assert!(extern_tree_prefix(&argv, 7, false, 0, 0, 2).is_ok());
    assert!(extern_tree_prefix(&argv, 7, true, 0, 0, 2).is_err());
    assert_eq!(bare.input_visits(), FAMILY_ENV_VISITS);
    assert_eq!(bare.unused([0, FAMILY_ENV_VISITS, 0, MULTI_EXTERN_VISITS]),
               Some(FAMILY_ENV_VISITS + MULTI_EXTERN_VISITS));
    assert_eq!(bare.unused([0, 0, 0, MULTI_EXTERN_VISITS + 1]), None);
    assert_eq!(FamilyRequest::SingleExtern.unused([0, 0, 0, EXTERN_VISITS + 1]), None);
}

#[test]
fn extern_tree_windows_preserve_plain_extern_and_cap_shared_input_work() {
    let one = FamilyRequest::ExternTrees { env: false, count: 1 };
    let two = FamilyRequest::ExternTrees { env: true, count: 2 };
    let full = FamilyRequest::ExternTrees { env: true, count: 64 };
    assert_eq!(one.quote(), FamilyRequest::SingleExtern.quote());
    assert_eq!(two.quote(), one.quote() + 2 * FAMILY_ENV_VISITS);
    assert_eq!(full.input_visits(), CARGO_INPUT_VISITS);
    let inputs = 3 * FAMILY_ENV_VISITS;
    assert_eq!(two.unused([1, inputs, 1, EXTERN_VISITS]), Some(inputs + EXTERN_VISITS + 2));
    assert_eq!(two.unused([0, inputs + 1, 0, 0]), None);
    assert_eq!(two.unused([0, 0, 0, EXTERN_VISITS + 1]), None);
}

// Long wrappers and the search batch share one typed membership walk.
// Pay from the wrapper first, then from the unspent link reservation.
// Keep the original walk ceiling even when both windows have room.
fn link_input_work(
    searches: usize,
    inputs: &mut usize,
    links: &mut usize,
    walk: impl FnOnce(&mut usize) -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    if searches <= MAX_WIDE_SEARCH {
        return walk(inputs);
    }
    let available = CARGO_INPUT_VISITS.checked_sub(*inputs).ok_or(LINK)?;
    let shared = available.min(*links);
    *links -= shared;
    let mut work = std::mem::take(inputs) + shared;
    walk(&mut work).map_err(|reason| match reason {
        "rustc_contributor_work_limit" => "rustc_family_long_input_work",
        _ => reason,
    })?;
    let unused = shared.min(work);
    *links += unused;
    *inputs = work - unused;
    Ok(())
}

// Check the requested inputs in one walk. Reject ambiguous pending paths,
// then check the exact configured owner, root, path, kind and metadata of
// each typed File before accepting a match.
struct LinkInputs<'a> {
    pending: std::collections::HashMap<&'a str, &'a AnalysisArtifact>,
    seen: std::collections::HashSet<slug_build_api_v2::AnalysisDepsetNodeIdentity>,
    include_trees: bool,
}

// Keep the allocation-free shallow probes for small search sets. Larger
// sets can exhaust a link window by revisiting the same depset per File.
const MIN_SEARCH_BATCH: usize = 16;

enum LinkPrefix<'a> {
    SearchOnly,
    Transitive(&'a [AnalysisArtifact]),
    Cli(&'a [AnalysisArtifact], [&'a AnalysisArtifact; 3]),
    Cargo(CargoPrefix, &'a [AnalysisArtifact]),
}

fn require_link_inputs<'a>(
    inputs: &slug_build_api_v2::ArtifactInputs,
    arguments: &'a [AnalysisArtifact],
    contributors: impl ExactSizeIterator<Item = &'a AnalysisArtifact>,
    prefix: LinkPrefix<'a>,
    remaining: &mut usize,
) -> Result<(), &'static str> {
    use slug_build_api_v2::ArtifactInputSource;
    let include_trees = arguments.len() > 2;
    let (prefix, local_envs, cli) = match prefix {
        LinkPrefix::SearchOnly
            if arguments.is_empty() && contributors.len() >= MIN_SEARCH_BATCH =>
        {
            (&[][..], 0, None)
        }
        LinkPrefix::Transitive(files) if !arguments.is_empty() => (files, 0, None),
        LinkPrefix::Cli(trees, extra)
            if contributors.len() == CLI_SEARCH && arguments.len() == CLI_ARGS
                && trees.len() == CLI_TREES =>
        {
            (trees, 0, Some(extra))
        }
        LinkPrefix::Cargo(layout, files)
            if layout.wide == (contributors.len() > MAX_LINK_ROLES)
                && layout.accepts(arguments.len()) && files.len() == layout.envs + layout.trees =>
        {
            (files, layout.envs, None)
        }
        _ => return Err(ROLE),
    };
    let wide = contributors.len() > MAX_LINK_ROLES;
    let long = contributors.len() > MAX_WIDE_SEARCH;
    if long
        && cli.is_none()
        && (local_envs != 0 || !long_link_batch(contributors.len(), arguments.len(), prefix.len()))
    {
        return Err(ROLE);
    }
    if !long && arguments.len() > MAX_FILES
        || contributors.len() == 0
        || wide && !include_trees
        || (include_trees
            && local_envs == 0
            && !(arguments.len()..=MAX_TREE_ROLES + 1).contains(&prefix.len()))
        || (!include_trees && !prefix.is_empty())
    {
        return Err(ROLE);
    }
    let mut pending = std::collections::HashMap::new();
    let regular =
        contributors.len() + arguments.len() + cli.as_ref().map_or(0, |files| files.len());
    let allowed_envs = if long { 0 } else { local_envs.max(1) };
    let total = regular + prefix.len();
    super::rustc_contributors::debit(remaining, 2 * total)?;
    pending.try_reserve(total).map_err(|_| ROLE)?;
    let mut trees = 0;
    for (index, file) in arguments
        .iter()
        .chain(contributors)
        .chain(cli.into_iter().flatten())
        .chain(prefix)
        .enumerate()
    {
        let AnalysisArtifact::Derived { output, .. } = file else {
            return Err(ROLE);
        };
        // Local Cargo has exactly the declared number of environment Files
        // before its directories. A transitive prefix has zero or one env.
        match output.kind() {
            ActionOutputKind::File if index < regular + allowed_envs => {}
            ActionOutputKind::Directory if index >= regular + local_envs => trees += 1,
            _ => return Err(ROLE),
        }
        if output.path().len() > MAX_PATH_BYTES {
            return Err(ROLE);
        }
        super::rustc_contributors::debit(remaining, 1 + output.path().len().div_ceil(64))?;
        if pending.insert(output.path(), file).is_some() {
            return Err(ROLE);
        }
    }
    let min_trees = if local_envs == 0 {
        arguments.len()
    } else {
        prefix.len() - local_envs
    };
    if include_trees && !(min_trees..=MAX_TREE_ROLES).contains(&trees) {
        return Err(ROLE);
    }
    let mut batch = LinkInputs {
        pending,
        seen: Default::default(),
        include_trees,
    };
    for source in inputs.sources() {
        super::rustc_contributors::debit(remaining, 1)?;
        match source {
            ArtifactInputSource::Direct(file) => batch.member(file, remaining)?,
            ArtifactInputSource::Depset(set) => batch.visit(set.retained_depset(), 32, remaining)?,
            ArtifactInputSource::FilesToRun(_) => continue,
        }
        if batch.pending.is_empty() {
            return Ok(());
        }
    }
    Err("rustc_family_link_input")
}

impl LinkInputs<'_> {
    fn member(&mut self, file: &AnalysisArtifact, remaining: &mut usize) -> Result<(), &'static str> {
        let AnalysisArtifact::Derived { owner, output } = file else {
            return Ok(());
        };
        if (output.kind() != ActionOutputKind::File
            && !(self.include_trees && output.kind() == ActionOutputKind::Directory))
            || output.path().len() > MAX_PATH_BYTES
        {
            return Ok(());
        }
        super::rustc_contributors::debit(remaining, 1 + output.path().len().div_ceil(64))?;
        if let Some(expected) = self.pending.remove(output.path()) {
            let AnalysisArtifact::Derived { owner: other, .. } = expected else {
                return Err(ROLE);
            };
            if !std::sync::Arc::ptr_eq(owner.configuration_backing(), other.configuration_backing()) {
                let bytes = owner.configuration().len().min(other.configuration().len());
                super::rustc_contributors::debit(remaining, bytes.div_ceil(256))?;
            }
            if expected != file {
                return Err("rustc_family_link_input");
            }
        }
        Ok(())
    }

    fn visit(
        &mut self,
        set: &slug_build_api_v2::AnalysisDepset,
        depth: usize,
        remaining: &mut usize,
    ) -> Result<(), &'static str> {
        use slug_build_api_v2::AnalysisDepsetSuccessor;
        if depth == 0 {
            return Err("rustc_family_link_depth");
        }
        // Charge the node, guarded identity and table entry before growth.
        super::rustc_contributors::debit(remaining, 3)?;
        self.seen.try_reserve(1).map_err(|_| ROLE)?;
        if !self.seen.insert(set.node_identity()) {
            return Ok(());
        }
        let slots = set.successors();
        super::rustc_contributors::debit(remaining, slots.len())?;
        for slot in slots {
            match slot {
                AnalysisDepsetSuccessor::Direct(value) => {
                    let AnalysisValueKind::Artifact(file) = value.kind() else {
                        return Err(ROLE);
                    };
                    self.member(file, remaining)?;
                }
                AnalysisDepsetSuccessor::Transitive(child) => self.visit(&child, depth - 1, remaining)?,
            }
            if self.pending.is_empty() {
                break;
            }
        }
        Ok(())
    }
}

// The graph also contains tools and the executable. Require the exact
// File in the Input role independently before comparing its paired coordinate.
fn family_env_input(
    inputs: &slug_build_api_v2::ArtifactInputs,
    file: &AnalysisArtifact,
    remaining: &mut usize,
) -> Result<(), &'static str> {
    family_input(inputs, file, remaining, 2)
}

fn family_input(
    inputs: &slug_build_api_v2::ArtifactInputs,
    file: &AnalysisArtifact,
    remaining: &mut usize,
    shallow_depth: usize,
) -> Result<(), &'static str> {
    use slug_build_api_v2::ArtifactInputSource;
    use slug_build_api_v2::depset::DepsetTraversalError;
    const OPEN: &str = "rustc_family_env_input";
    let mut charge = |visits: usize, bytes: usize| {
        *remaining = remaining
            .checked_sub(visits + bytes.div_ceil(64))
            .ok_or("rustc_family_env_work")?;
        Ok::<_, &'static str>(())
    };
    for input in inputs.sources() {
        charge(1, 0)?;
        let found = match input {
            ArtifactInputSource::Direct(value) => value == file,
            ArtifactInputSource::Depset(set) => {
                // collect_inputs puts env Files at the root, build script
                // outputs just below it and the flags and search paths one
                // level deeper. Crate outputs can be one further level
                // down under nolinkstamp_compile_inputs. A match proves
                // membership only, never position in the rendered argv.
                let root = set.retained_depset();
                for depth in 0..=shallow_depth {
                    if family_input_at_depth(root, file, depth, &mut charge)? {
                        return Ok(());
                    }
                }
                set.contains_charged(file, &mut charge, || OPEN)
                    .map_err(|err| match err {
                        DepsetTraversalError::Operation(reason) => reason,
                        _ => OPEN,
                    })?
            }
            ArtifactInputSource::FilesToRun(_) => false,
        };
        if found {
            return Ok(());
        }
    }
    Err(OPEN)
}

fn family_input_at_depth(
    set: &slug_build_api_v2::AnalysisDepset,
    file: &AnalysisArtifact,
    depth: usize,
    charge: &mut impl FnMut(usize, usize) -> Result<(), &'static str>,
) -> Result<bool, &'static str> {
    use slug_build_api_v2::AnalysisDepsetSuccessor;
    charge(1, 0)?;
    let slots = set.successors();
    charge(slots.len(), 0)?;
    for slot in slots {
        match slot {
            AnalysisDepsetSuccessor::Direct(value) if depth == 0 => {
                charge(1, 0)?;
                let AnalysisValueKind::Artifact(actual) = value.kind() else {
                    return Err("rustc_family_env_input");
                };
                if actual == file {
                    return Ok(true);
                }
            }
            AnalysisDepsetSuccessor::Transitive(child) if depth > 0 => {
                if family_input_at_depth(&child, file, depth - 1, charge)? {
                    return Ok(true);
                }
            }
            _ => {}
        }
    }
    Ok(false)
}

#[test]
fn wide_search_only_batch_requires_every_typed_input_in_one_paid_walk() {
    use slug_build_api_v2::AnalysisConfiguredTargetKey;
    use slug_build_api_v2::AnalysisDepset;
    use slug_build_api_v2::AnalysisValue;
    use slug_build_api_v2::ArtifactInputSource;
    use slug_build_api_v2::ArtifactInputs;
    use slug_build_api_v2::DepsetOrder;
    use slug_build_api_v2::FilesToRunProvider;
    use slug_build_api_v2::RetainedArtifactInputs;

    let root = crate::runtime::configured_output::test_root();
    let owner = |label| {
        AnalysisConfiguredTargetKey::new(
            CanonicalLabel::parse(label).unwrap(),
            root.configuration().canonical_bytes(),
        )
    };
    let dep = owner("@@//:dep");
    let file = |i: usize| AnalysisArtifact::Derived {
        owner: dep.clone(),
        output: ActionOutput::new(
            root.clone(),
            format!("p{i}/lib.rlib"),
            ActionOutputKind::File,
        ),
    };
    let search: Vec<_> = (0..29).map(file).collect();
    // Even before comparisons, 29 separate probes pay 26,100 root slots.
    let members = AnalysisDepset::new(
        DepsetOrder::Default,
        (29..900)
            .map(file)
            .chain(search.iter().rev().cloned())
            .map(AnalysisValue::artifact)
            .collect::<Vec<_>>(),
        vec![],
    )
    .unwrap();
    let inputs = ArtifactInputs::new(vec![ArtifactInputSource::Depset(
        RetainedArtifactInputs::new(members).unwrap(),
    )]);
    let mut old = MULTI_EXTERN_VISITS;
    assert_eq!(
        search
            .iter()
            .try_for_each(|file| family_input(&inputs, file, &mut old, 5)),
        Err("rustc_family_env_work")
    );

    let check = |inputs: &ArtifactInputs, files: &[AnalysisArtifact], work: &mut usize| {
        require_link_inputs(inputs, &[], files.iter(), LinkPrefix::SearchOnly, work)
    };
    for count in [MIN_SEARCH_BATCH, 26, 29] {
        let mut left = MULTI_EXTERN_VISITS;
        assert_eq!(check(&inputs, &search[..count], &mut left), Ok(()));
        let cost = MULTI_EXTERN_VISITS - left;
        let mut exact = cost;
        assert_eq!(check(&inputs, &search[..count], &mut exact), Ok(()));
        assert_eq!(exact, 0);
        assert!(check(&inputs, &search[..count], &mut (cost - 1)).is_err());
    }
    let mut left = MULTI_EXTERN_VISITS;
    assert!(check(&inputs, &search[..MIN_SEARCH_BATCH - 1], &mut left).is_err());
    assert!(
        require_link_inputs(
            &inputs,
            &[],
            search.iter(),
            LinkPrefix::Transitive(&[]),
            &mut left
        )
        .is_err()
    );
    assert!(
        require_link_inputs(
            &inputs,
            &search[..1],
            search[1..].iter(),
            LinkPrefix::SearchOnly,
            &mut left
        )
        .is_err()
    );
    let mut wrong = search.clone();
    let AnalysisArtifact::Derived { owner: actual, .. } = &mut wrong[0] else {
        unreachable!()
    };
    *actual = owner("@@//:foreign");
    assert_eq!(
        check(&inputs, &wrong, &mut left),
        Err("rustc_family_link_input")
    );
    wrong[0] = search[1].clone();
    assert_eq!(check(&inputs, &wrong, &mut left), Err(ROLE));
    let mut sources: Vec<_> = search[1..]
        .iter()
        .cloned()
        .map(ArtifactInputSource::Direct)
        .collect();
    sources.push(ArtifactInputSource::FilesToRun(
        FilesToRunProvider::single_executable_without_support(search[0].clone()),
    ));
    assert_eq!(
        check(&ArtifactInputs::new(sources), &search, &mut left),
        Err("rustc_family_link_input")
    );
}

#[test]
fn link_arg_batch_requires_every_typed_input_and_charges_the_walk() {
    use slug_build_api_v2::{
        AnalysisConfiguredTargetKey, AnalysisDepset, AnalysisValue, ArtifactInputSource,
        ArtifactInputs, DepsetOrder, FilesToRunProvider, RetainedArtifactInputs,
    };
    let root = crate::runtime::configured_output::test_root();
    let file = |owner: &str, path: &str| AnalysisArtifact::Derived {
        owner: AnalysisConfiguredTargetKey::new(
            CanonicalLabel::parse(owner).unwrap(),
            root.configuration().canonical_bytes(),
        ),
        output: ActionOutput::new(root.clone(), path, ActionOutputKind::File),
    };
    let arg = file("@@//:script", "a.linksearchpaths");
    let other = file("@@//:foreign", "a.linksearchpaths");
    let search = [file("@@//:b", "b/libb.rlib"), file("@@//:a", "a/liba.rlib")];
    let members = AnalysisDepset::new(
        DepsetOrder::Default,
        search.iter().rev().cloned().map(AnalysisValue::artifact).collect::<Vec<_>>(),
        vec![],
    )
    .unwrap();
    let set = ArtifactInputSource::Depset(RetainedArtifactInputs::new(members).unwrap());
    let check = |source, left: &mut usize| {
        let inputs = ArtifactInputs::new(vec![set.clone(), set.clone(), source]);
        require_link_inputs(
            &inputs,
            std::slice::from_ref(&arg),
            search.iter(),
            LinkPrefix::Transitive(&[]),
            left,
        )
    };
    let direct = ArtifactInputSource::Direct(arg.clone());
    let mut left = CARGO_INPUT_VISITS;
    assert_eq!(check(direct.clone(), &mut left), Ok(()));
    let paid = CARGO_INPUT_VISITS - left;
    let mut exact = paid;
    assert_eq!(check(direct.clone(), &mut exact), Ok(()));
    assert_eq!(exact, 0);
    assert!(check(direct.clone(), &mut (paid - 1)).is_err());
    assert!(check(ArtifactInputSource::Direct(other), &mut left).is_err());
    let tool = FilesToRunProvider::single_executable_without_support(arg.clone());
    assert!(check(ArtifactInputSource::FilesToRun(tool), &mut left).is_err());
    let incomplete = ArtifactInputs::new(vec![direct]);
    let one = std::slice::from_ref(&arg);
    assert!(
        require_link_inputs(
            &incomplete,
            one,
            search.iter(),
            LinkPrefix::Transitive(&[]),
            &mut left
        )
        .is_err()
    );
    assert!(
        require_link_inputs(
            &incomplete,
            one,
            one.iter(),
            LinkPrefix::Transitive(&[]),
            &mut left
        )
        .is_err()
    );

    let second = file("@@//:second", "second.linksearchpaths");
    let both = [arg.clone(), second.clone()];
    let check_both = |files: &[AnalysisArtifact], last, work: &mut usize| {
        let inputs = ArtifactInputs::new(vec![
            ArtifactInputSource::Direct(last),
            set.clone(),
            ArtifactInputSource::Direct(arg.clone()),
        ]);
        require_link_inputs(
            &inputs,
            files,
            search.iter(),
            LinkPrefix::Transitive(&[]),
            work,
        )
    };
    let mut left = CARGO_INPUT_VISITS;
    assert_eq!(check_both(&both, second.clone(), &mut left), Ok(()));
    let paid = CARGO_INPUT_VISITS - left;
    assert!(check_both(&both, second.clone(), &mut (paid - 1)).is_err());
    let wrong_owner = file("@@//:foreign", "second.linksearchpaths");
    assert!(check_both(&both, wrong_owner, &mut left).is_err());
    assert!(check_both(&both, arg.clone(), &mut left).is_err());
    assert!(check_both(&[arg.clone(), arg.clone()], second, &mut left).is_err());
}

#[test]
fn wide_search_batch_checks_all_213_files_and_43_trees() {
    check_link_batch_inputs(213, 31, 32, 43);
}

#[test]
fn long_link_input_work_settles_the_single_walk_once() {
    let charge = |searches, mut inputs, mut links, visits| {
        let result = link_input_work(searches, &mut inputs, &mut links, |left| {
            super::rustc_contributors::debit(left, visits)
        });
        (result, inputs, links)
    };
    assert!(charge(MAX_WIDE_SEARCH, 4, 7, 5).0.is_err());
    for searches in [MAX_WIDE_SEARCH + 1, MAX_LONG_SEARCH, CLI_SEARCH] {
        assert_eq!(charge(searches, 4, 7, 2), (Ok(()), 2, 7));
        assert_eq!(charge(searches, 4, 7, 6), (Ok(()), 0, 5));
        assert_eq!(charge(searches, 4, 7, 11), (Ok(()), 0, 0));
        assert_eq!(
            charge(searches, 4, 7, 12),
            (Err("rustc_family_long_input_work"), 0, 0)
        );
        assert_eq!(
            charge(searches, 4, CARGO_INPUT_VISITS, CARGO_INPUT_VISITS),
            (Ok(()), 0, 4)
        );
        assert!(charge(searches, 4, CARGO_INPUT_VISITS, CARGO_INPUT_VISITS + 1).0.is_err());
    }
}

#[test]
fn long_search_batch_checks_all_283_files_and_51_trees() {
    check_link_batch_inputs(283, 43, 39, 51);
}

#[test]
fn cli_search_batch_requires_root_and_both_compile_data_inputs() {
    let mut work = MULTI_EXTERN_VISITS;
    assert!(WideSearch::new(284, ["a", "b"].into_iter(), &mut work).is_err());
    check_link_batch_inputs(284, 1, 39, 51);
}

fn check_link_batch_inputs(search: usize, direct: usize, arguments: usize, substitutions: usize) {
    use slug_build_api_v2::AnalysisConfiguredTargetKey;
    use slug_build_api_v2::ArtifactInputSource;
    use slug_build_api_v2::ArtifactInputs;

    let root = crate::runtime::configured_output::test_root();
    let owner = AnalysisConfiguredTargetKey::new(
        CanonicalLabel::parse("@@//:dep").unwrap(),
        root.configuration().canonical_bytes(),
    );
    let make = |i, leaf: &str, kind| AnalysisArtifact::Derived {
        owner: owner.clone(),
        output: ActionOutput::new(
            root.clone(),
            format!("{}/{i}/{leaf}", "x".repeat(128)),
            kind,
        ),
    };
    let files: Vec<_> = (0..search)
        .map(|i| make(i, "lib.rlib", ActionOutputKind::File))
        .collect();
    let args: Vec<_> = (0..arguments)
        .map(|i| make(i, "x.linksearchpaths", ActionOutputKind::File))
        .collect();
    let trees: Vec<_> = (0..substitutions)
        .map(|i| make(i, "out", ActionOutputKind::Directory))
        .collect();
    let names: Vec<_> = (0..direct).map(|i| format!("dep_{i}")).collect();
    let mut left = MULTI_EXTERN_VISITS;
    let mut index = WideSearch::new(search, names.iter().map(String::as_str), &mut left).unwrap();
    for (i, file) in files.iter().enumerate() {
        let AnalysisArtifact::Derived { output, .. } = file else {
            unreachable!()
        };
        let parent = output.path().strip_suffix("/lib.rlib").unwrap();
        SearchContributor::observe(file, parent, true, &mut left).unwrap();
        index
            .insert(parent, output.path(), i, i, &mut left)
            .unwrap();
    }
    for i in (0..direct).rev() {
        assert_eq!(index.take(&files[i].path(), &mut left), Ok(i));
    }
    let extra =
        ["bootstrap_main.rs", "helper", "worker"].map(|leaf| make(0, leaf, ActionOutputKind::File));
    let mut sources = files
        .iter()
        .chain(&args)
        .chain(&trees)
        .rev()
        .cloned()
        .map(ArtifactInputSource::Direct)
        .collect::<Vec<_>>();
    if search == CLI_SEARCH {
        sources.extend(extra.iter().cloned().map(ArtifactInputSource::Direct));
    }
    let inputs = ArtifactInputs::new(sources);
    if search == CLI_SEARCH {
        let absent = make(1, "missing", ActionOutputKind::File);
        for index in 0..3 {
            let mut required = extra.each_ref();
            required[index] = &absent;
            let mut work = CARGO_INPUT_VISITS;
            assert_eq!(
                require_link_inputs(
                    &inputs,
                    &args,
                    files.iter(),
                    LinkPrefix::Cli(&trees, required),
                    &mut work
                ),
                Err("rustc_family_link_input"),
            );
        }
    }
    if search > MAX_WIDE_SEARCH {
        let mut prefix = vec![make(0, "env", ActionOutputKind::File)];
        prefix.extend_from_slice(&trees);
        let mut work = CARGO_INPUT_VISITS;
        assert_eq!(
            require_link_inputs(
                &inputs,
                &args,
                files.iter(),
                LinkPrefix::Transitive(&prefix),
                &mut work
            ),
            Err(ROLE),
        );
    }
    let check = |work: &mut usize| {
        require_link_inputs(
            &inputs,
            &args,
            files.iter(),
            if search == CLI_SEARCH {
                LinkPrefix::Cli(&trees, extra.each_ref())
            } else {
                LinkPrefix::Transitive(&trees)
            },
            work,
        )
    };
    let mut left = CARGO_INPUT_VISITS;
    check(&mut left).unwrap();
    let cost = CARGO_INPUT_VISITS - left;
    assert!(check(&mut (cost - 1)).is_err());
    let mut exact = cost;
    check(&mut exact).unwrap();
    assert_eq!(exact, 0);
}

#[test]
fn link_arg_many_charges_one_typed_batch_including_env_and_trees() {
    use slug_build_api_v2::AnalysisConfiguredTargetKey;
    use slug_build_api_v2::ArtifactInputSource;
    use slug_build_api_v2::ArtifactInputs;
    use slug_build_api_v2::FilesToRunProvider;
    let root = crate::runtime::configured_output::test_root();
    let file = |owner: &str, path: &str, kind| AnalysisArtifact::Derived {
        owner: AnalysisConfiguredTargetKey::new(
            CanonicalLabel::parse(owner).unwrap(),
            root.configuration().canonical_bytes(),
        ),
        output: ActionOutput::new(root.clone(), path, kind),
    };
    let args = ["a", "b", "c"].map(|id| {
        file(
            &format!("@@//:{id}"),
            &format!("{id}.linksearchpaths"),
            ActionOutputKind::File,
        )
    });
    let search = [file("@@//:crate", "crate/lib.rlib", ActionOutputKind::File)];
    let env = file("@@//:env", "env", ActionOutputKind::File);
    let trees =
        ["b", "a", "c"].map(|id| file(&format!("@@//:{id}"), id, ActionOutputKind::Directory));
    let prefix = [
        env.clone(),
        trees[0].clone(),
        trees[1].clone(),
        trees[2].clone(),
    ];
    let check =
        |requested: &[AnalysisArtifact], supplied: &[AnalysisArtifact], left: &mut usize| {
            let mut sources = args
                .iter()
                .chain(&search)
                .chain(supplied)
                .rev()
                .cloned()
                .map(ArtifactInputSource::Direct)
                .collect::<Vec<_>>();
            let tool = FilesToRunProvider::single_executable_without_support(env.clone());
            sources.push(ArtifactInputSource::FilesToRun(tool));
            require_link_inputs(
                &ArtifactInputs::new(sources),
                &args,
                search.iter(),
                LinkPrefix::Transitive(requested),
                left,
            )
        };
    let mut left = CARGO_INPUT_VISITS;
    assert_eq!(check(&prefix, &prefix, &mut left), Ok(()));
    let paid = CARGO_INPUT_VISITS - left;
    assert!(check(&prefix, &prefix, &mut (paid - 1)).is_err());
    assert_eq!(check(&trees, &trees, &mut left), Ok(()));
    assert!(check(&prefix, &trees, &mut left).is_err());
    assert!(check(&prefix, &prefix[..3], &mut left).is_err());
    let mut wrong = prefix.clone();
    wrong[3] = file("@@//:c", "c", ActionOutputKind::File);
    assert!(check(&prefix, &wrong, &mut left).is_err());
    wrong[3] = file("@@//:other", "c", ActionOutputKind::Directory);
    assert!(check(&prefix, &wrong, &mut left).is_err());
    wrong[3] = file("@@//:c", "env", ActionOutputKind::Directory);
    assert!(check(&wrong, &wrong, &mut left).is_err());
}

#[test]
fn cargo_links_batch_requires_both_environment_files_and_each_unique_tree() {
    use slug_build_api_v2::AnalysisConfiguredTargetKey;
    use slug_build_api_v2::ArtifactInputSource;
    use slug_build_api_v2::ArtifactInputs;
    use slug_build_api_v2::FilesToRunProvider;
    let root = crate::runtime::configured_output::test_root();
    let make = |path: &str, kind| AnalysisArtifact::Derived {
        owner: AnalysisConfiguredTargetKey::new(
            CanonicalLabel::parse("@@//:script").unwrap(),
            root.configuration().canonical_bytes(),
        ),
        output: ActionOutput::new(root.clone(), path, kind),
    };
    let file = |path| make(path, ActionOutputKind::File);
    let args = [
        "dep.linksearchpaths",
        "local.linksearchpaths",
        "local.flags",
        "local.linkflags",
    ]
    .map(file);
    let search = [file("crate/lib.rlib")];
    for (toml, trees) in [(true, 2), (true, 4), (false, 2), (false, 3)] {
        let layout = CargoPrefix::new(toml, trees);
        let mut prefix = Vec::new();
        if toml {
            prefix.push(file("toml"));
        }
        prefix.push(file("local.env"));
        for dir in ["local", "dep", "macro1", "macro2"]
            .into_iter()
            .take(layout.trees)
        {
            prefix.push(make(dir, ActionOutputKind::Directory));
        }
        let check = |missing: Option<usize>, expected: &[AnalysisArtifact], work: &mut usize| {
            let mut sources = args
                .iter()
                .chain(&search)
                .chain(&prefix)
                .enumerate()
                .filter(|(i, _)| Some(*i) != missing)
                .map(|(_, item)| ArtifactInputSource::Direct(item.clone()))
                .collect::<Vec<_>>();
            let tool = FilesToRunProvider::single_executable_without_support(
                prefix[layout.envs - 1].clone(),
            );
            sources.push(ArtifactInputSource::FilesToRun(tool));
            require_link_inputs(
                &ArtifactInputs::new(sources),
                &args,
                search.iter(),
                LinkPrefix::Cargo(layout, expected),
                work,
            )
        };
        let mut left = CARGO_INPUT_VISITS;
        assert_eq!(check(None, &prefix, &mut left), Ok(()));
        let paid = CARGO_INPUT_VISITS - left;
        let mut exact = paid;
        assert_eq!(check(None, &prefix, &mut exact), Ok(()));
        assert_eq!(exact, 0);
        assert!(check(None, &prefix, &mut (paid - 1)).is_err());
        for i in 0..args.len() + search.len() + prefix.len() {
            assert_eq!(
                check(Some(i), &prefix, &mut left),
                Err("rustc_family_link_input")
            );
        }
        let mut wrong = prefix.clone();
        wrong[layout.envs + 1] = prefix[layout.envs].clone();
        assert!(check(None, &wrong, &mut left).is_err());
        wrong[layout.envs + 1] = file("dep");
        assert!(check(None, &wrong, &mut left).is_err());
        assert!(check(None, &prefix[1..], &mut left).is_err());
    }
}

#[test]
fn wide_arg_dispatch_pays_each_edge_and_expands_only_shared_nodes_once() {
    use slug_build_api_v2::{AnalysisDepset, AnalysisValue, DepsetOrder};

    let node = |name, children| {
        let file = AnalysisArtifact::Source(CanonicalLabel::parse(name).unwrap());
        AnalysisDepset::new(
            DepsetOrder::Default,
            vec![AnalysisValue::artifact(file)],
            children,
        )
        .unwrap()
    };
    // A singleton would be inlined. The two independently allocated
    // copies have the same leaves but distinct guarded identities.
    let leaf = || node("@@//:a", vec![node("@@//:b", vec![])]);
    let diamond = |a, b| {
        let left = node("@@//:left", vec![a]);
        let right = node("@@//:right", vec![b]);
        node("@@//:root", vec![left, right])
    };
    let shared = leaf();
    let root = diamond(shared.clone(), shared);
    // Four bodies, four child edges and five direct slots.
    let mut work = CARGO_INPUT_VISITS;
    assert_eq!(wide_arg_slots(&root, 13, &mut work), Ok(5));
    let paid = CARGO_INPUT_VISITS - work;
    assert_eq!(paid, 13 + 5 * 3);
    assert!(wide_arg_slots(&root, 13, &mut (paid - 1)).is_err());
    assert!(wide_arg_slots(&root, 12, &mut work).is_err());
    assert!(bound_arg_visits(&root, 16, &mut 13).is_err());
    let separate = diamond(leaf(), leaf());
    assert!(wide_arg_slots(&separate, 13, &mut work).is_err());
    assert_eq!(wide_arg_slots(&separate, 16, &mut work), Ok(7));
    assert_eq!(root.to_list().len(), 5);
    assert_eq!(separate.to_list().len(), 5);

    // The iterative walk uses the same shape budget along a deep path.
    // A repeated leaf can only reduce the actual callback count.
    let mut deep = leaf();
    for _ in 0..20 {
        deep = node("@@//:again", vec![deep]);
    }
    assert!(bound_arg_visits(&deep, 16, &mut 1024).is_err());
    assert_eq!(wide_arg_slots(&deep, 63, &mut work), Ok(22));
    assert!(wide_arg_slots(&deep, 62, &mut work).is_err());
    assert_eq!(deep.to_list().len(), 3);
}

#[test]
fn family_env_file_requires_the_exact_input_within_the_shared_visit_limit() {
    use slug_build_api_v2::AnalysisConfiguredTargetKey;
    use slug_build_api_v2::AnalysisDepset;
    use slug_build_api_v2::AnalysisValue;
    use slug_build_api_v2::ArtifactInputSource;
    use slug_build_api_v2::ArtifactInputs;
    use slug_build_api_v2::DepsetOrder;
    use slug_build_api_v2::FilesToRunProvider;
    use slug_build_api_v2::RetainedArtifactInputs;
    let root = crate::runtime::configured_output::test_root();
    let file = |owner| AnalysisArtifact::Derived {
        owner: AnalysisConfiguredTargetKey::new(
            CanonicalLabel::parse(owner).unwrap(),
            root.configuration().canonical_bytes(),
        ),
        output: ActionOutput::new(root.clone(), "cargo.env", ActionOutputKind::File),
    };
    let env = file("@@//:env");
    let other = file("@@//:foreign");
    assert_eq!(env.path(), other.path());
    let row = |file: &AnalysisArtifact, children| {
        AnalysisDepset::new(
            DepsetOrder::Default,
            vec![AnalysisValue::artifact(file.clone())],
            children,
        )
        .unwrap()
    };
    let input = |set| {
        ArtifactInputs::new(vec![ArtifactInputSource::Depset(
            RetainedArtifactInputs::new(set).unwrap(),
        )])
    };
    // A singleton child would be inlined into the root as a direct leaf.
    let child = |member: &AnalysisArtifact| row(member, vec![row(&file("@@//:second"), vec![])]);
    let direct_root = row(&env, vec![child(&other)]);
    assert!(direct_root.successors().any(|slot| matches!(
        slot,
        slug_build_api_v2::AnalysisDepsetSuccessor::Transitive(_)
    )));
    // One root and its two slots, one child and its two direct leaves.
    let mut dispatch = 6;
    assert_eq!(bound_arg_visits(&direct_root, 2, &mut dispatch), Ok(()));
    assert_eq!(dispatch, 0);
    assert!(bound_arg_visits(&direct_root, 2, &mut 5).is_err());
    assert!(bound_arg_visits(&direct_root, 1, &mut 6).is_err());
    let direct = input(direct_root);
    // Source, root, two slots and one exact comparison. No child scratch fits.
    let mut exact = 5;
    assert_eq!(family_env_input(&direct, &env, &mut exact), Ok(()));
    assert_eq!(exact, 0);
    assert_eq!(
        family_env_input(&direct, &env, &mut 4),
        Err("rustc_family_env_work")
    );
    let nested = input(row(&other, vec![child(&env)]));
    assert_eq!(
        family_env_input(&nested, &env, &mut 5),
        Err("rustc_family_env_work")
    );
    assert_eq!(family_env_input(&nested, &env, &mut 2048), Ok(()));
    let deep = input(row(&other, vec![row(&other, vec![row(&other, vec![child(&env)])])]));
    let mut left = EXTERN_VISITS;
    assert_eq!(family_input(&deep, &env, &mut left, 3), Ok(()));
    let cost = EXTERN_VISITS - left;
    assert!(cost < 64);
    assert_eq!(family_input(&deep, &env, &mut (cost - 1), 3), Err("rustc_family_env_work"));
    let executable = FilesToRunProvider::single_executable_without_support(env.clone());
    for wrong in [
        input(row(&other, vec![])),
        ArtifactInputs::new(vec![ArtifactInputSource::FilesToRun(executable)]),
    ] {
        assert_eq!(
            family_env_input(&wrong, &env, &mut 2048),
            Err("rustc_family_env_input")
        );
    }
}

fn verify_wrapper_words(
    observed: &ObservedSpawnArguments<'_>, range: &Range<usize>, files: &[ArtifactSlot<'_>],
) -> Result<(), &'static str> {
    let [1, end, ..] = observed.segment_ends() else { return Err(RANGE) };
    let argv = observed.argv();
    let words = argv.get(1..*end).ok_or(RANGE)?;
    if *end >= MAX_WORDS || words.len() % 2 != 0 || files.is_empty()
        || range.start < 1 || range.end > *end || range.end.checked_sub(range.start) != Some(files.len() * 2)
        || argv.get(*end).map(String::as_str) != Some("--")
    {
        return Err(RANGE);
    }
    let mut expected = range.start;
    for (index, pair) in words.chunks_exact(2).enumerate() {
        let flag = pair[0].as_str();
        if !matches!(flag, "--arg-file" | "--env-file" | "--subst" | "--volatile-status-file"
            | "--stable-status-file" | "--out-dir" | "--rustc-output-format"
            | "--rustc-quit-on-rmeta" | "--output-file" | "--require-explicit-unstable-features")
            || pair[1] == "--"
        {
            return Err(RANGE);
        }
        let position = 1 + index * 2;
        if flag == "--arg-file" {
            if expected != position || !range.contains(&position)
                || files[(position - range.start) / 2].output.path() != pair[1].as_str()
            {
                return Err(RANGE);
            }
            expected += 2;
        }
    }
    (expected == range.end).then_some(()).ok_or(RANGE)
}

#[test]
fn stdlib_members_share_one_exact_producer_lookup_per_file() {
    use std::cell::Cell;
    use std::sync::Arc;

    use slug_analysis_v2::ConfigurationKey;
    use slug_analysis_v2::ConfiguredActionOwnerContext;
    use slug_analysis_v2::ConfiguredNodeResult;
    use slug_analysis_v2::ConfiguredTargetKey;
    use slug_build_api_v2::ActionKind;
    use slug_build_api_v2::ActionSpec;
    use slug_build_api_v2::AnalysisConfiguredTargetKey;
    use slug_build_api_v2::AnalysisDepset;
    use slug_build_api_v2::AnalysisValue;
    use slug_build_api_v2::DepsetOrder;
    use slug_build_api_v2::RunfilesPackageDepset;
    use slug_query_v2::receipt::GraphReceiptLimits;
    use slug_query_v2::receipt::GraphReceiptVerb;
    use slug_query_v2::receipt::GraphReceiptWriter;

    use super::plain_file_owner::FileOwnerFrame;
    use super::rust_dirname_owner::verify_stdlib_words_with_members;
    use super::rust_dirname_owner::write_eager_file_frame;
    let output_root = crate::runtime::configured_output::test_root();
    let key = ConfiguredTargetKey::new(
        CanonicalLabel::parse("@@//:stdlib").unwrap(),
        ConfigurationKey::from_slug(output_root.configuration().clone()),
    );
    let owner = key.artifact_owner();
    let outputs = (0..36)
        .map(|n| {
            ActionOutput::new(
                output_root.clone(),
                format!("stdlib/group{}/lib{n}", n % 2),
                ActionOutputKind::File,
            )
        })
        .collect::<Vec<_>>();
    let context = Arc::new(ConfiguredActionOwnerContext::unresolved_default(key.clone()).unwrap());
    let specs = outputs
        .iter()
        .map(|output| {
            ActionSpec::new(
                ActionKind::Write {
                    content: "x".into(),
                    is_executable: false,
                },
                "FileWrite",
                vec![output.clone()],
            )
        })
        .collect::<Vec<_>>();
    let node = ConfiguredNodeResult::new_rule(
        key,
        ProviderCollection::from_values(Vec::new(), false).unwrap(),
        None,
        RunfilesPackageDepset::empty(),
    )
    .with_action_specs(specs, vec![context])
    .unwrap();
    let mut producers = Producers::new();
    for (n, action) in node.actions().iter().enumerate() {
        super::register_producer(
            &mut producers,
            &owner,
            &action.outputs()[0],
            super::Producer {
                declaration: action,
                ordinal: n as u32,
                slot: 0,
            },
        )
        .unwrap();
    }
    let artifacts = outputs
        .iter()
        .map(|output| AnalysisArtifact::Derived {
            owner: owner.clone(),
            output: output.clone(),
        })
        .collect::<Vec<_>>();
    let root = outputs[0]
        .path()
        .rsplit_once('/')
        .unwrap()
        .0
        .rsplit_once('/')
        .unwrap()
        .0;
    let mapped = AnalysisDepset::new(
        DepsetOrder::Default,
        artifacts
            .iter()
            .cloned()
            .map(AnalysisValue::artifact)
            .collect::<Vec<_>>(),
        vec![],
    )
    .unwrap();
    let words = [
        "-L".to_owned(),
        artifacts[0].dirname(),
        "-L".to_owned(),
        artifacts[1].dirname(),
    ];
    let frame = || FileOwnerFrame::new(2, 3, mapped.node_identity());
    let writer = |visits| {
        GraphReceiptWriter::new(
            GraphReceiptVerb::Aquery,
            "stdlib_member_groups",
            GraphReceiptLimits::new(1, visits, 128 << 10, 16),
        )
        .unwrap()
    };
    // Reproduce the former preflight, body and range lookups on the same
    // immutable members. The new frame must commit identical wire bytes.
    let lookups = Cell::new(0);
    let legacy_lookup = |file: &AnalysisArtifact| {
        lookups.set(lookups.get() + 1);
        super::declared_artifact_coordinate(&producers, file)
    };
    let legacy_member_limit = Cell::new(false);
    let previous = |visits| -> Result<_, GraphReceiptError> {
        let mut legacy = writer(visits);
        legacy.record(3, |row| {
            write_eager_file_frame(frame(), &mapped, row, 7, &legacy_lookup)?;
            let offered = row.remaining_visits();
            let mut remaining = offered;
            verify_stdlib_words_with_members(&mapped, &words, &mut remaining, |file, _, work| {
                let AnalysisArtifact::Derived { owner, output } = file else {
                    return Err(STDLIB_MEMBER);
                };
                let label = owner.label();
                let bytes = owner.configuration().len()
                    + label.package().repo().as_str().len()
                    + label.package().package().as_str().len()
                    + label.target().as_str().len()
                    + output.path().len();
                *work = work.checked_sub(2 + bytes.div_ceil(64)).ok_or_else(|| {
                    legacy_member_limit.set(true);
                    GraphReceiptError::Limit(GraphReceiptLimit::Visits)
                })?;
                lookups.set(lookups.get() + 1);
                ArtifactSlot::resolve(&producers, file).map_err(|_| STDLIB_MEMBER)?;
                Ok(())
            })?;
            row.charge_shape_visits(offered - remaining)
        })?;
        legacy.finish()
    };
    let ordinary = super::RUSTC_FILE_ROLE_VISITS;
    assert_eq!(
        previous(ordinary),
        Err(GraphReceiptError::Limit(GraphReceiptLimit::Visits))
    );
    // Only the reference needs extra headroom to finish counting its
    // redundant lookups and provide a complete wire digest for comparison.
    lookups.set(0);
    let legacy = previous(ordinary + 36 * (3 + owner.configuration().len().div_ceil(64))).unwrap();
    legacy_member_limit.set(false);
    assert_eq!(lookups.get(), 108);
    let prove = |visits| -> Result<_, GraphReceiptError> {
        lookups.set(0);
        let mut rows = PendingStdlibMembers::new(36, root).unwrap();
        let mut writer = writer(visits);
        writer.record(3, |row| {
            frame().write_direct_coordinates(row, 7, &mapped, |file| {
                lookups.set(lookups.get() + 1);
                rows.bind(&producers, file)
            })?;
            let offered = row.remaining_visits();
            let mut remaining = offered;
            verify_stdlib_words_with_members(&mapped, &words, &mut remaining, |_, group, work| {
                rows.group(group, work)
            })?;
            row.charge_shape_visits(offered - remaining)
        })?;
        let digest = writer.finish()?;
        let spare: usize = outputs[2..]
            .iter()
            .map(|output| {
                let bytes = output.path().len();
                root.len().div_ceil(64) + bytes.div_ceil(64) - (bytes - root.len()).div_ceil(64)
            })
            .sum();
        assert_eq!(rows.directories, 2);
        assert_eq!(rows.spare_visits, spare);
        assert!(spare > 0 && spare < digest.visits);
        Ok((rows.finish().map_err(|_| STDLIB_MEMBER)?, digest))
    };
    let (finished, full) = prove(ordinary).unwrap();
    assert_eq!(lookups.get(), 36);
    assert_eq!(
        (full.sha256, full.encoded_bytes),
        (legacy.sha256, legacy.encoded_bytes)
    );
    assert!(full.visits < legacy.visits);
    assert_eq!(
        previous(legacy.visits - 1),
        Err(GraphReceiptError::Limit(GraphReceiptLimit::Visits))
    );
    assert!(legacy_member_limit.get());
    assert_eq!(prove(legacy.visits - 1).unwrap().1, full);
    assert_eq!(finished.len(), 36);
    assert!(
        finished
            .iter()
            .enumerate()
            .all(|(n, row)| row.file.producer == n && usize::from(row.group) == n % 2)
    );
    assert_eq!(prove(full.visits).unwrap().1, full);
    assert!(matches!(
        prove(full.visits - 1),
        Err(GraphReceiptError::Limit(GraphReceiptLimit::Visits))
    ));
    // Even identical values in a new node cannot supply the range roles.
    let separate = AnalysisDepset::new(
        DepsetOrder::Default,
        artifacts
            .iter()
            .cloned()
            .map(AnalysisValue::artifact)
            .collect::<Vec<_>>(),
        vec![],
    )
    .unwrap();
    let mut foreign = writer(8192);
    assert!(
        foreign
            .record(3, |row| frame().write_direct_coordinates(
                row,
                7,
                &separate,
                |_| panic!("foreign member visited")
            ))
            .is_err()
    );
    assert!(foreign.finish().is_err());
    let mut wrong_root = PendingStdlibMembers::new(36, "foreign/root").unwrap();
    for file in &artifacts {
        wrong_root.bind(&producers, file).unwrap();
    }
    assert_eq!(wrong_root.group(0, &mut 8192), Err(STDLIB_MEMBER));
    assert!(wrong_root.finish().is_err());
    // The first directory is in scope, the second has an equally long
    // sibling path. The callback must check the new group independently.
    let mut sibling = PendingStdlibMembers::new(36, &words[1]).unwrap();
    for file in &artifacts {
        sibling.bind(&producers, file).unwrap();
    }
    let mut charged = 0;
    let result = verify_stdlib_words_with_members(&mapped, &words, &mut 8192, |_, group, work| {
        let before = *work;
        let result = sibling.group(group, work);
        charged += before - *work;
        result
    });
    assert_eq!(result, Err(STDLIB_MEMBER));
    assert_eq!(charged, 2 * (2 + words[1].len().div_ceil(64)));
    assert_eq!(sibling.spare_visits, 0);
    assert!(sibling.finish().is_err());
    let mut partial = PendingStdlibMembers::new(36, root).unwrap();
    assert_eq!(partial.bind(&producers, &artifacts[0]), Ok((0, 0)));
    let foreign = AnalysisArtifact::Derived {
        owner: AnalysisConfiguredTargetKey::new(
            CanonicalLabel::parse("@@//:foreign").unwrap(),
            output_root.configuration().canonical_bytes(),
        ),
        output: outputs[1].clone(),
    };
    assert_eq!(foreign.path(), artifacts[1].path());
    assert_eq!(partial.bind(&producers, &foreign), Err(STDLIB_MEMBER));
    assert!(partial.group(0, &mut 8192).is_err());
    assert!(partial.finish().is_err());
    let mut wrong = Producers::new();
    wrong.insert(
        (owner.clone(), &node.actions()[1].outputs()[0]),
        super::Producer {
            declaration: &node.actions()[1],
            ordinal: 1,
            slot: 1,
        },
    );
    let mut partial = PendingStdlibMembers::new(36, root).unwrap();
    assert_eq!(partial.bind(&wrong, &artifacts[1]), Err(STDLIB_MEMBER));
    assert!(partial.finish().is_err());
}
