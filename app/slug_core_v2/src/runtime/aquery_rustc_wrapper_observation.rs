//! Exact process-wrapper File operands from one admitted Aquery render.

use std::ops::Range;

use sha2::{Digest, Sha256};

use slug_analysis_v2::ConfiguredAction;
use slug_build_api_v2::{
    ActionOutput, ActionOutputKind, AnalysisArtifact, RetainedArgCall, RetainedCommandLineSegment,
    RetainedScalarValue, RetainedSpawnInvocation, SpawnExecutable,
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
pub(in crate::runtime) const MAX_LOGICAL_SIDECAR: usize = (8 << 10) + 64 * MAX_WORDS;
const LOGICAL_WORD_BYTES: usize = 4 << 20;
const LOGICAL: &str = "rustc_logical_word_bound";

/// Exact unspilled logical strings from the already-observed action render.
/// Word hashes are independent of host path normalization and retain order.
pub(in crate::runtime) struct LogicalWords {
    pub(in crate::runtime) raw_sha256: [u8; 32],
    pub(in crate::runtime) hashes: Vec<[u8; 32]>,
    pub(in crate::runtime) primary_roles: Vec<(u16, &'static str)>,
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
        let raw_sha256 = Self::digest(argv, |word| hashes.push(Sha256::digest(word.as_bytes()).into()))?;
        Ok(Self { raw_sha256, hashes, primary_roles })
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

pub(in crate::runtime) fn primary_role_name(name: &str) -> Option<&'static str> {
    match name {
        "wrapper_output" => Some("wrapper_output"),
        "emit_link" => Some("emit_link"),
        "emit_metadata" => Some("emit_metadata"),
        "emit_dep_info" => Some("emit_dep_info"),
        _ => None,
    }
}

fn primary_output_words(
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
    for segment in spawn.command_line().segments() {
        work = work.checked_sub(1).ok_or(LOGICAL)?;
        let RetainedCommandLineSegment::ArgsSnapshot(args) = segment else { continue };
        for call in args.recipe().calls() {
            work = work.checked_sub(1).ok_or(LOGICAL)?;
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
    fn resolve(producers: &Producers<'a>, file: &AnalysisArtifact) -> Result<(Self, [u16; 2]), &'static str> {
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
    pub(in crate::runtime) parameter_link: Option<ParameterExecutionLink>,
}

pub(in crate::runtime) struct Observation<'a> {
    pub(in crate::runtime) declarations: [u8; 32],
    pub(in crate::runtime) primary: ArtifactSlot<'a>,
    pub(in crate::runtime) wrapper: ArtifactSlot<'a>,
    pub(in crate::runtime) files: Vec<ArtifactSlot<'a>>,
    pub(in crate::runtime) range: Range<usize>,
    pub(in crate::runtime) paths: Option<Result<PathRoles<'a>, &'static str>>,
    pub(in crate::runtime) logical_words: Option<Result<LogicalWords, &'static str>>,
}

pub(in crate::runtime) struct Probe<'a> {
    request: Request<'a>,
    declarations: [u8; 32],
    calls: RustcObservedCalls,
    donor: Result<Option<SysrootDonor<'a>>, &'static str>,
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
        Self { request, declarations, calls, donor, roles, source, files, observation: None }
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
                    parameter_link,
                })
            });
            let logical_words = self.request.logical_words.then(|| {
                if observed.argv().len() > MAX_WORDS {
                    return Err(LOGICAL);
                }
                let primary_roles = primary_output_words(action, observed, primary.output)?;
                LogicalWords::capture(observed.argv(), primary_roles)
            });
            Ok(Observation { declarations: self.declarations, primary, wrapper, files, range, paths, logical_words })
        })());
    }

    pub(in crate::runtime) fn finish(self) -> Result<Observation<'a>, &'static str> {
        self.observation.unwrap_or(Err(SCOPE))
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
