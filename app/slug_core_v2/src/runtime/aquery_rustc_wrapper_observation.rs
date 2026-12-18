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

use super::rustc_sysroot::SysrootDonor;
use super::{
    MAX_PATH_BYTES, Producers, RustcObservedCallRanges, RustcObservedCalls, RustcRenderedCalls,
    RustcSourceCrateRoot, pinned_rustc_source_crate_root, rustc_source_root_word,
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
        argv: &[String], primary_roles: Vec<(u16, &'static str)>,
    ) -> Result<Self, &'static str> {
        let mut hashes = Vec::new();
        if argv.is_empty() || argv.len() > MAX_WORDS {
            return Err(LOGICAL);
        }
        hashes.try_reserve_exact(argv.len()).map_err(|_| LOGICAL)?;
        // Keep only one closed grammar byte per actual word. The optional
        // diagnosis has no effect on either raw or normalized authority.
        let mut grammar = Vec::new();
        let mut grammar = grammar.try_reserve_exact(argv.len()).ok().map(|_| grammar);
        let mut search_operand = false;
        let raw_sha256 = Self::digest(argv, |word| {
            hashes.push(Sha256::digest(word.as_bytes()).into());
            if let Some(grammar) = grammar.as_mut() {
                grammar.push(if search_operand && word.contains('/') && !word.starts_with('-') {
                    16
                } else { word_grammar(word) });
            }
            search_operand = word == "-L";
        })?;
        Ok(Self { raw_sha256, hashes, primary_roles, grammar })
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
    let mut grammar=LogicalWords::capture(&argv,Vec::new()).unwrap().grammar.unwrap();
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
    let spawn = action.spawn_spec().ok_or(LOGICAL)?;
    let owner = action.context().owner().artifact_owner();
    let argv = observed.argv();
    let [1, end, ..] = observed.segment_ends() else { return Err(LOGICAL) };
    if argv.get(*end).map(String::as_str) != Some("--") {
        return Err(LOGICAL);
    }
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
                let mut positions = (*end + 2..argv.len()).filter(|&position| argv[position] == expected);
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
            let region = if prefix.is_some() { *end + 2..argv.len() } else { 1..*end };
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
    inputs: &mut InputRoles,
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
        inputs.require(coordinate)?;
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
    calls: &[RetainedArgCall], argv: &[String], end: usize, role: TreeRole,
    producers: &Producers<'a>,
) -> Result<Vec<(u16, TreeRole, ArtifactSlot<'a>)>, &'static str> {
    let mut positions = (1..end).step_by(2).filter(|&position| argv[position] == role.flag());
    let mut rows = Vec::new();
    for call in calls {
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
                let [RetainedScalarValue::Artifact(AnalysisArtifact::Derived { owner, output })] = values.as_ref() else { return Err(LOGICAL) };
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

fn tree_words<'a>(action: &ConfiguredAction, observed: &ObservedSpawnArguments<'_>, producers: &Producers<'a>) -> Vec<(u16, TreeRole, ArtifactSlot<'a>)> {
    let Some(spawn) = action.spawn_spec() else { return Vec::new() };
    let Some(RetainedCommandLineSegment::ArgsSnapshot(snapshot)) = spawn.command_line().segments().first() else { return Vec::new() };
    let argv = observed.argv();
    let [1, end, ..] = observed.segment_ends() else { return Vec::new() };
    let calls = snapshot.recipe().calls();
    if *end >= argv.len() || argv.len() > MAX_WORDS || (*end - 1) % 2 != 0
        || argv[*end] != "--" || calls.len() > MAX_WORDS { return Vec::new(); }
    let mut result = Vec::new();
    for role in [TreeRole::OutDir, TreeRole::SubstDir] {
        if let Ok(rows) = tree_word_group(calls, argv, *end, role, producers) {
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
                let donor = donor.prove_typed(&rendered, donor_range, producers)?;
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
                self.roles.as_mut().ok().and_then(|roles| env_file_words(action, observed, producers, roles).ok()).unwrap_or_default()
            } else { Vec::new() };
            let tree_roles = if self.request.logical_words { tree_words(action, observed, producers) } else { Vec::new() };
            let stdlib_search = self.stdlib_file_roles.take().map(|prepared| {
                let paths=paths.as_ref().and_then(|entry|entry.as_ref().ok()).ok_or("rustc_stdlib_path_donor")?;
                let parameter=&paths.parameter_link.as_ref().ok_or("rustc_stdlib_parameter")?.parameter;
                let rendered=RustcRenderedCalls {observed,parameter,declarations:&self.declarations,ordinal};
                prove_stdlib_search(prepared,&rendered,self.calls,&ranges,producers,&paths.donor)
            });
            Ok(Observation { declarations: self.declarations, primary, wrapper, files, range, paths, logical_words, env_files, tree_roles, stdlib_search })
        })());
    }

    pub(in crate::runtime) fn finish(self) -> Result<Observation<'a>, &'static str> {
        self.observation.unwrap_or(Err(SCOPE))
    }
}

fn prove_stdlib_search<'a>(
    prepared:super::PreparedRustcFileRoles<'a>, rendered:&RustcRenderedCalls<'_>, calls:RustcObservedCalls,
    ranges:&RustcObservedCallRanges, producers:&Producers<'a>, donor:&ArtifactSlot<'a>,
) -> Result<StdlibSearchObservation<'a>, &'static str> {
    use slug_query_v2::receipt::{GraphReceiptError,GraphReceiptLimit};
    const SHAPE:GraphReceiptError=GraphReceiptError::Unsupported("rustc_stdlib_search_member");
    let count=prepared.owner.stdlib_file_count();
    if !(1..=MAX_STDLIB_FILES).contains(&count) {return Err("rustc_stdlib_search_bound");}
    let range=calls.range(ranges,prepared.stdlib).ok_or("rustc_stdlib_search_range")?;
    let root=donor.output.path().rsplit_once('/').ok_or("rustc_stdlib_path_donor")?.0;
    // Selected-only diagnostic scratch, one bounded borrowed File row per
    // authentic direct member. The existing 8192-visit receipt budget pays
    // the actual member joins, and no vector grows after this admission.
    let mut members=Vec::new();
    members.try_reserve_exact(count).map_err(|_|"rustc_stdlib_search_bound")?;
    if members.capacity()!=count {return Err("rustc_stdlib_search_bound");}
    let mut phase = super::RustcFileRoleProofPhase::Initial;
    let (_,digest)=prepared.prove_with_members(rendered,calls,ranges,producers,true,&mut phase,|file,group,work| {
        let AnalysisArtifact::Derived { owner,output }=file else {return Err(SHAPE);};
        if members.len()==count {return Err(SHAPE);}
        // The declared File producer lookup is separately paid here. Its
        // configuration is already hashed, but conservatively quote exact
        // comparison bytes. Exact producer kind/owner/config are rechecked
        // against the paired graph; never infer them from this root path.
        let label=owner.label();
        let bytes=owner.configuration().len()+label.package().repo().as_str().len()
            +label.package().package().as_str().len()+label.target().as_str().len()+output.path().len();
        *work=work.checked_sub(2+bytes.div_ceil(64))
            .ok_or(GraphReceiptError::Limit(GraphReceiptLimit::Visits))?;
        let (file,_)=ArtifactSlot::resolve(producers,file).map_err(|_|SHAPE)?;
        if !file.output.path().strip_prefix(root).is_some_and(|tail|tail.starts_with('/') && tail.len()>1)
        {return Err(SHAPE);}
        members.push(StdlibSearchMember {group,file});
        Ok(())
    }).map_err(|error|match error {
        GraphReceiptError::Limit(limit)=>phase.limit_reason(limit), _=>"rustc_stdlib_search_member",
    })?;
    if members.len()!=count {return Err("rustc_stdlib_search_member");}
    Ok(StdlibSearchObservation {range:[range.start,range.end],members,digest})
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
