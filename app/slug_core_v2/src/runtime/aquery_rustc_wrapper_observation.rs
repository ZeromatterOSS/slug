//! Exact process-wrapper File operands from one admitted Aquery render.

use std::ops::Range;

use slug_analysis_v2::ConfiguredAction;
use slug_build_api_v2::{
    ActionOutput, ActionOutputKind, AnalysisArtifact, RetainedSpawnInvocation, SpawnExecutable,
};
use slug_build_api_v2::actions::ObservedSpawnArguments;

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
const SCOPE: &str = "rustc_wrapper_selected_action";
const ROLE: &str = "rustc_wrapper_regular_file_role";
const RANGE: &str = "rustc_wrapper_argv_range";

#[derive(Clone, Copy)]
pub(in crate::runtime) struct Request<'a> {
    pub(super) action: &'a ConfiguredAction,
    pub(super) ordinal: usize,
    call: [usize; 2],
    source: Option<Result<RustcSourceCrateRoot<'a>, &'static str>>,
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
        Ok(Self { action, ordinal, call: [0, call as usize], source })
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

pub(in crate::runtime) struct PathRoles<'a> {
    pub(in crate::runtime) source: &'a CanonicalLabel,
    pub(in crate::runtime) source_position: u16,
    pub(in crate::runtime) donor: ArtifactSlot<'a>,
    pub(in crate::runtime) donor_position: u16,
    pub(in crate::runtime) donor_digest: [u8; 32],
}

pub(in crate::runtime) struct Observation<'a> {
    pub(in crate::runtime) declarations: [u8; 32],
    pub(in crate::runtime) primary: ArtifactSlot<'a>,
    pub(in crate::runtime) wrapper: ArtifactSlot<'a>,
    pub(in crate::runtime) files: Vec<ArtifactSlot<'a>>,
    pub(in crate::runtime) range: Range<usize>,
    pub(in crate::runtime) paths: Option<Result<PathRoles<'a>, &'static str>>,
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
                Ok::<_, &'static str>(PathRoles {
                    source: source.label,
                    source_position: source_range.start as u16,
                    donor: ArtifactSlot { producer: usize::from(donor.producer[0]), output },
                    donor_position: donor_position as u16,
                    donor_digest: donor.digest,
                })
            });
            Ok(Observation { declarations: self.declarations, primary, wrapper, files, range, paths })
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
