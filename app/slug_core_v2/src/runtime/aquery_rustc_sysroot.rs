//! Same-render proof of the pinned rules_rust sysroot path donor.

use slug_analysis_v2::ConfiguredAction;
use slug_analysis_v2::ConfiguredActionView;
use slug_analysis_v2::ConfiguredSymlinkActionView;
use slug_analysis_v2::ConfiguredTargetKey;
use slug_analysis_v2::ConfiguredToolchainSelection;
use slug_build_api_v2::ActionKind;
use slug_build_api_v2::ActionOutputKind;
use slug_build_api_v2::ActionOutput;
use slug_build_api_v2::AnalysisArtifact;
use slug_build_api_v2::AnalysisConfiguredTargetKey;
use slug_build_api_v2::AnalysisValueKind;
use slug_build_api_v2::RetainedArgCall;
use slug_build_api_v2::RetainedArgsInputs;
use slug_build_api_v2::RetainedCommandLineSegment;
use slug_build_api_v2::RetainedScalarValue;
use slug_build_api_v2::RetainedSpawnArgsSnapshot;
use slug_build_api_v2::actions::ObservedSpawnArguments;
use slug_build_api_v2::RetainedVectorOptions;
use slug_build_api_v2::RetainedVectorSource;
use slug_build_api_v2::analysis_value::owner_witness::WitnessBudget;
use slug_build_api_v2::analysis_value::owner_witness::WitnessError;
use slug_build_api_v2::analysis_value::owner_witness::WitnessWriter;
use slug_build_api_v2::published_value::PublishedValueRef;

use super::MAX_PATH_BYTES;
use super::Producers;
use super::{BOOTSTRAP_FLAGS, RustcFlags, RustcLogicalCalls, RustcRenderedCalls};
use super::label_components;
use super::rust_dirname_owner::selected_rust_toolchain;
use super::rustc_contributors::output_coordinate;
use super::rustc_mapper::MAX_MAPPER_SOURCE_ROWS;
use super::rustc_mapper::PinnedFileMapper;
use super::rustc_mapper::pinned_file_mapper;
use super::rustc_wrapper::ArtifactSlot;

const SHAPE: &str = "rustc_sysroot_registration";
const FIELD: &str = "rustc_sysroot_selected_anchor";
const PRODUCER: &str = "rustc_sysroot_producer_missing";
const RANGE: &str = "rustc_sysroot_rendered_word";
const LIMIT: &str = "rustc_sysroot_limit";
pub(super) const VISITS: usize = 4096;

#[derive(Clone, Copy)]
pub(super) enum CompilerLaunch<'a> {
    Wrapped(usize),
    Bootstrap(&'a AnalysisArtifact),
}

pub(super) struct SysrootDonor<'a> {
    pub(super) call: [usize; 2],
    row: usize,
    selected: &'a ConfiguredToolchainSelection,
    anchor: &'a AnalysisArtifact,
    registration: Option<&'a str>,
    mapper: &'a PublishedValueRef,
    work: usize,
}

pub(super) struct ProvedSysrootDonor<'a> {
    pub(super) anchor: &'a AnalysisArtifact,
    pub(super) producer: [u16; 2],
    pub(super) positions: [usize; 6],
    pub(super) digest: [u8; 32],
    pub(super) unused_visits: usize,
    row: usize,
}

impl<'a> SysrootDonor<'a> {
    pub(super) fn admit(action: &'a ConfiguredAction) -> Result<Self, &'static str> {
        let mut work = VISITS;
        Self::admit_with_work(action, &mut work)
    }

    pub(super) fn admit_with_work(
        action: &'a ConfiguredAction,
        work: &mut usize,
    ) -> Result<Self, &'static str> {
        let spawn = action.spawn_spec().ok_or(SHAPE)?;
        let context = action.context().toolchain().ok_or(FIELD)?;
        let (row, toolchain) =
            selected_rust_toolchain(context.rows(), work).map_err(|_| FIELD)?;
        let selected = toolchain.selected().ok_or(FIELD)?;
        let anchor = selected_anchor(selected, work)?;
        let AnalysisArtifact::Derived { output, .. } = anchor else {
            return Err(FIELD);
        };
        let mut found = None;
        for (segment, args) in spawn.command_line().segments().iter().enumerate() {
            charge(work, 1)?;
            let RetainedCommandLineSegment::ArgsSnapshot(args) = args else {
                continue;
            };
            for (call, operation) in args.recipe().calls().iter().enumerate() {
                charge(work, 1)?;
                let RetainedArgCall::AddAll(vector) = operation else {
                    continue;
                };
                let options = vector.options();
                if options.format_each.as_deref() != Some("--sysroot=%s") {
                    continue;
                }
                // A second same-format registration is ambiguous even if its singleton differs.
                if found.is_some() || !sysroot_options(options) {
                    return Err(SHAPE);
                }
                let RetainedVectorSource::Mapped {
                    inputs: RetainedArgsInputs::Sequence(operands),
                    mapper,
                    registration_location,
                } = vector.source()
                else {
                    return Err(SHAPE);
                };
                let [operand] = operands.as_ref() else {
                    return Err(SHAPE);
                };
                let AnalysisValueKind::Artifact(AnalysisArtifact::Derived {
                    owner,
                    output: retained,
                }) = operand.kind()
                else {
                    return Err(SHAPE);
                };
                if !retained.shares_backing_with(output)
                    || !owner_matches(owner, selected.actual_implementation(), work)?
                {
                    return Err(FIELD);
                }
                charge(work, MAX_MAPPER_SOURCE_ROWS)?;
                let mapper = mapper.published_callable();
                if pinned_file_mapper(mapper) != Some(PinnedFileMapper::Dirname) {
                    return Err(SHAPE);
                }
                found = Some(([segment, call], registration_location.as_deref(), mapper));
            }
        }
        let (call, registration, mapper) = found.ok_or(SHAPE)?;
        Ok(Self {
            call,
            row,
            selected,
            anchor,
            registration,
            mapper,
            work: *work,
        })
    }

    /// Only the completed ordered probe can settle this mapper reservation.
    pub(super) fn ordered_spare_visits(&self) -> usize {
        super::rust_dirname_owner::ordered_mapper_spare(self.mapper)
    }

    /// The pinned toolchain publishes rustc from the same generated sysroot
    /// as the anchor. Independently bind its exact File to the launch segment
    /// and its declared executable symlink, without spending donor proof work.
    pub(super) fn compiler_word(
        &self, action: &ConfiguredAction, observed: &ObservedSpawnArguments<'_>,
        producers: &Producers<'_>, source_position: usize,
    ) -> Result<([u16; 2], u16, &'a ActionOutput), &'static str> {
        let mut work = VISITS;
        self.compiler_word_with_work(action, observed, producers, CompilerLaunch::Wrapped(source_position), &mut work)
            .map(|(coordinate, position, output, _)| (coordinate, position, output))
    }

    pub(super) fn compiler_word_with_work<'p>(
        &self,
        action: &ConfiguredAction,
        observed: &ObservedSpawnArguments<'_>,
        producers: &Producers<'p>,
        route: CompilerLaunch<'_>,
        work: &mut usize,
    ) -> Result<([u16; 2], u16, &'a ActionOutput, Option<ArtifactSlot<'p>>), &'static str> {
        let (owner, output) = selected_compiler(self.selected, self.anchor, work)?;
        let spawn = action.spawn_spec().ok_or(SHAPE)?;
        let segments = spawn.command_line().segments();
        let (launch, script) = match route {
            CompilerLaunch::Wrapped(_) => {
                let Some(RetainedCommandLineSegment::ArgsSnapshot(launch)) = segments.get(1) else { return Err(SHAPE) };
                (launch, None)
            }
            CompilerLaunch::Bootstrap(script) => {
                // rustc.bzl's no-process-wrapper branch supplies only rustc_path
                // and rustc_flags. The latter has a conditional spill policy.
                let [RetainedCommandLineSegment::ArgsSnapshot(launch), RetainedCommandLineSegment::ArgsSnapshot(flags)] = segments else { return Err(SHAPE) };
                if spawn.mnemonic() != "Rustc" || self.call[0] != 1 || !bootstrap_flags(flags) {
                    return Err(SHAPE);
                }
                let script = bootstrap_script(script, observed.argv().first().ok_or(RANGE)?, producers, work)?;
                (launch, Some(script))
            }
        };
        if launch.param_file().is_some() || !observed.execution_directories_for(spawn) { return Err(SHAPE); }
        let position = compiler_launch_word(launch.recipe().calls(), observed.argv(), observed.segment_ends(), route, owner, output)?;
        let coordinate = compiler_coordinate(owner, output, producers, work)?;
        Ok((coordinate, position, output, script))
    }

    pub(super) fn prove(
        self,
        rendered: &RustcRenderedCalls<'_>,
        range: Option<std::ops::Range<usize>>,
        producers: &Producers<'_>,
    ) -> Result<serde_json::Value, &'static str> {
        let proof = self.prove_typed(&rendered.logical(), range, producers)?;
        Ok(serde_json::json!({
            "status": "proved", "role": "selected_toolchain_path_donor",
            "positions": proof.positions, "producer": proof.producer, "toolchain_row": proof.row,
            "sha256": hex::encode(proof.digest),
        }))
    }

    pub(super) fn prove_typed(
        mut self,
        rendered: &RustcLogicalCalls<'_>,
        range: Option<std::ops::Range<usize>>,
        producers: &Producers<'_>,
    ) -> Result<ProvedSysrootDonor<'a>, &'static str> {
        let producer = anchor_coordinate(self.anchor, producers, &mut self.work)?;
        let range = range.ok_or(RANGE)?;
        let (lines, words) = rendered.words(self.call[0], range.clone())?;
        let word = checked_sysroot_word(self.anchor, words, &mut self.work)?;
        let positions = [
            self.call[0],
            self.call[1],
            range.start,
            range.end,
            lines.start,
            lines.end,
        ];
        let mut budget = WitnessBudget::new(self.work, 16 << 10);
        let digest = (|| {
            let mut wire = WitnessWriter::new(
                &mut budget,
                match rendered.flags {
                    RustcFlags::Forced(_) => b"slug-rustc-selected-toolchain-sysroot-donor-v1",
                    RustcFlags::Bootstrap(_) => b"slug-rustc-bootstrap-sysroot-donor-v1",
                },
            )?;
            wire.bytes(rendered.declarations)?;
            wire.count(rendered.ordinal as usize)?;
            wire.count(0)?; // Bound primary output slot of the rendered Rustc action.
            wire.count(self.row)?;
            wire.label(self.selected.declaration())?;
            // The same declaration receipt names this exact implementation owner.
            wire.count(usize::from(producer[0]))?;
            wire.count(usize::from(producer[1]))?;
            wire.tag(u8::from(self.registration.is_some()))?;
            if let Some(location) = self.registration {
                wire.text(location)?;
            }
            for position in positions {
                wire.count(position)?;
            }
            match rendered.flags {
                RustcFlags::Forced(parameter) => {
                    wire.text(&parameter.path)?;
                    wire.text(&parameter.digest)?;
                    wire.text(&parameter.argv_sha256)?;
                }
                RustcFlags::Bootstrap(digest) => {
                    wire.text(BOOTSTRAP_FLAGS)?;
                    wire.bytes(&digest)?;
                }
            }
            wire.text(word)?;
            Ok::<_, WitnessError>(wire.finish())
        })()
        .map_err(|_| LIMIT)?;
        Ok(ProvedSysrootDonor {
            anchor: self.anchor,
            producer,
            positions,
            digest,
            unused_visits: budget.remaining().0,
            row: self.row,
        })
    }
}

fn sysroot_options(options: &RetainedVectorOptions) -> bool {
    options.format_each.as_deref() == Some("--sysroot=%s")
        && options.arg_name.is_none()
        && options.before_each.is_none()
        && options.join_with.is_none()
        && options.format_joined.is_none()
        && options.omit_if_empty
        && !options.uniquify
        && options.expand_directories
        && options.terminate_with.is_none()
}

fn charge(work: &mut usize, visits: usize) -> Result<(), &'static str> {
    *work = work.checked_sub(visits).ok_or(LIMIT)?;
    Ok(())
}

fn owner_matches(
    owner: &AnalysisConfiguredTargetKey,
    key: &ConfiguredTargetKey,
    work: &mut usize,
) -> Result<bool, &'static str> {
    let config = key.configuration().slug_configuration().ok_or(FIELD)?;
    let shared = std::sync::Arc::ptr_eq(
        owner.configuration_backing(),
        config.canonical_bytes_backing(),
    );
    let label_work = |label: &slug_identity_v2::CanonicalLabel| {
        let ([repo, package, target], mapping) = label_components(label);
        1 + [repo, package, target]
            .into_iter()
            .chain(mapping)
            .map(|part| part.len().div_ceil(64))
            .sum::<usize>()
    };
    let bytes = if shared {
        0
    } else {
        owner
            .configuration()
            .len()
            .min(config.canonical_bytes().len())
    };
    charge(
        work,
        label_work(owner.label())
            + owner
                .toolchain_execution_platform()
                .map_or(0, |label| label_work(label))
            + bytes.div_ceil(256),
    )?;
    Ok(owner.label() == key.label()
        && owner.toolchain_execution_platform() == key.toolchain_execution_platform()
        && (shared || owner.configuration() == config.canonical_bytes()))
}

fn selected_anchor<'a>(
    selected: &'a ConfiguredToolchainSelection,
    work: &mut usize,
) -> Result<&'a AnalysisArtifact, &'static str> {
    let info = selected.info();
    charge(work, info.fields().len())?;
    if !info.identity().is_builtin("ToolchainInfo")
        || !matches!(
            info.field("_toolchain_generated_sysroot")
                .map(|value| value.kind()),
            Some(AnalysisValueKind::Boolean(true))
        )
    {
        return Err(FIELD);
    }
    let Some(AnalysisValueKind::Artifact(anchor @ AnalysisArtifact::Derived { owner, output })) =
        info.field("sysroot_anchor").map(|value| value.kind())
    else {
        return Err(FIELD);
    };
    if output.kind() != ActionOutputKind::File
        || !owner_matches(owner, selected.actual_implementation(), work)?
    {
        return Err(FIELD);
    }
    Ok(anchor)
}

fn selected_compiler<'a>(
    selected: &'a ConfiguredToolchainSelection, anchor: &AnalysisArtifact, work: &mut usize,
) -> Result<(&'a AnalysisConfiguredTargetKey, &'a ActionOutput), &'static str> {
    let info = selected.info();
    charge(work, info.fields().len())?;
    let Some(AnalysisValueKind::Artifact(AnalysisArtifact::Derived { owner, output })) =
        info.field("rustc").map(|value| value.kind()) else { return Err(FIELD) };
    if output.kind() != ActionOutputKind::File || output.path().len() > MAX_PATH_BYTES
        || !owner_matches(owner, selected.actual_implementation(), work)?
    { return Err(FIELD); }
    let AnalysisArtifact::Derived { output: anchor, .. } = anchor else { return Err(FIELD) };
    let root = anchor.path().rsplit_once('/').ok_or(RANGE)?.0;
    if output.path().strip_prefix(root) != Some("/bin/rustc") { return Err(RANGE); }
    Ok((owner, output))
}

fn bootstrap_flags(flags: &RetainedSpawnArgsSnapshot) -> bool {
    flags.recipe().write_format() == slug_build_api_v2::RetainedParamFileFormat::Multiline
        && flags.param_file().is_some_and(|p| !p.use_always() && p.flag_format() == "@%s")
}

// The script is the executable of the two-segment launch. Keep its
// symlink slot separate from the Rustc-produced process_wrapper role.
fn bootstrap_script<'p>(
    script: &AnalysisArtifact, word: &str, producers: &Producers<'p>, work: &mut usize,
) -> Result<ArtifactSlot<'p>, &'static str> {
    use slug_identity_v2::CanonicalLabel;
    let AnalysisArtifact::Derived { owner, output } = script else { return Err(SHAPE) };
    if output.path().len() > MAX_PATH_BYTES { return Err(LIMIT); }
    charge(work, 16 + 2 * output.path().len().div_ceil(64))?;
    if output.path() != word
        || output.root_relative_path() != "external/rules_rust+/util/process_wrapper/bootstrap_process_wrapper.sh"
        || owner.label() != &CanonicalLabel::parse("@@rules_rust+//util/process_wrapper:bootstrap_process_wrapper").map_err(|_| FIELD)?
    { return Err(FIELD); }
    let producer = producers.get(&(owner.clone(), output)).ok_or(PRODUCER)?;
    let link = super::admitted_artifact_symlink(producer.declaration).ok_or(PRODUCER)?;
    let slug_build_api_v2::SymlinkTarget::Artifact {
        input: AnalysisArtifact::Source(source), require_executable: true, use_exec_root_for_source: false,
    } = link.target() else { return Err(PRODUCER) };
    if producer.slot != 0 || !link.output().shares_backing_with(output)
        || !owner_matches(owner, producer.declaration.context().owner(), work)?
        || source != &CanonicalLabel::parse("@@rules_rust+//util/process_wrapper/private:process_wrapper.sh").map_err(|_| FIELD)?
    { return Err(PRODUCER); }
    Ok(ArtifactSlot {
        producer: usize::from(u16::try_from(producer.ordinal).map_err(|_| LIMIT)?),
        output: link.output(),
    })
}

fn compiler_launch_word(
    calls: &[RetainedArgCall], argv: &[String], ends: &[usize], route: CompilerLaunch<'_>,
    owner: &AnalysisConfiguredTargetKey, output: &ActionOutput,
) -> Result<u16, &'static str> {
    let [RetainedArgCall::Scalar(delimiter), RetainedArgCall::Scalar(compiler)] = calls else { return Err(SHAPE) };
    let (None, RetainedScalarValue::String(separator), None) = delimiter.authored_parts() else { return Err(SHAPE) };
    let (None, RetainedScalarValue::Artifact(AnalysisArtifact::Derived { owner: retained_owner, output: retained_output }), None) = compiler.authored_parts() else { return Err(SHAPE) };
    if separator.as_str() != "--" || retained_owner != owner || !retained_output.shares_backing_with(output) { return Err(FIELD); }
    let end = match (route, ends) {
        (CompilerLaunch::Wrapped(source), [1, end, launch_end, ..])
            if end.checked_add(2) == Some(*launch_end) && *launch_end == source => *end,
        (CompilerLaunch::Bootstrap(_), [1, 3, last]) if *last == argv.len() && *last > 3 => 1,
        _ => return Err(RANGE),
    };
    if argv.get(end).map(String::as_str) != Some("--") || argv.get(end + 1).map(String::as_str) != Some(output.path())
    { return Err(RANGE); }
    u16::try_from(end + 1).map_err(|_| LIMIT)
}

fn compiler_coordinate(owner: &AnalysisConfiguredTargetKey, output: &ActionOutput, producers: &Producers<'_>, work: &mut usize) -> Result<[u16; 2], &'static str> {
    charge(work, 2 + output.path().len().div_ceil(64))?;
    let producer = producers.get(&(owner.clone(), output)).ok_or(PRODUCER)?;
    let view = ConfiguredSymlinkActionView::from_configured_action(producer.declaration).map_err(|_| PRODUCER)?;
    if producer.slot != 0 || producer.declaration.outputs().len() != 1
        || view.mnemonic() != "ExecutableSymlink" || !view.spec().output().shares_backing_with(output)
        || !owner_matches(owner, view.owner(), work)?
    { return Err(PRODUCER); }
    output_coordinate(producer, output).map_err(|_| PRODUCER)
}

fn anchor_coordinate(
    anchor: &AnalysisArtifact,
    producers: &Producers<'_>,
    work: &mut usize,
) -> Result<[u16; 2], &'static str> {
    let AnalysisArtifact::Derived { owner, output } = anchor else {
        return Err(FIELD);
    };
    if output.path().len() > MAX_PATH_BYTES {
        return Err(LIMIT);
    }
    charge(work, 2 + output.path().len().div_ceil(64))?;
    let producer = producers.get(&(owner.clone(), output)).ok_or(PRODUCER)?;
    let view = ConfiguredActionView::from_configured_action(producer.declaration)
        .map_err(|_| "rustc_sysroot_producer_not_file_write")?;
    if producer.slot != 0
        || !output.shares_backing_with(view.output())
        || !matches!(
            view.spec().kind(),
            ActionKind::Write {
                is_executable: false,
                ..
            }
        )
        || !owner_matches(owner, view.owner(), work)?
    {
        return Err("rustc_sysroot_producer_not_file_write");
    }
    output_coordinate(producer, output).map_err(|_| "rustc_sysroot_producer_not_file_write")
}

fn checked_sysroot_word<'a>(
    anchor: &AnalysisArtifact,
    words: &'a [String],
    work: &mut usize,
) -> Result<&'a str, &'static str> {
    let AnalysisArtifact::Derived { output, .. } = anchor else {
        return Err(FIELD);
    };
    let [word] = words else { return Err(RANGE) };
    if word.len() > MAX_PATH_BYTES {
        return Err(LIMIT);
    }
    charge(work, 1 + word.len().div_ceil(64))?;
    let (dirname, _) = output.path().rsplit_once('/').ok_or(RANGE)?;
    if dirname.is_empty()
        || word.bytes().any(|byte| matches!(byte, 0 | b'\r' | b'\n'))
        || word.strip_prefix("--sysroot=") != Some(dirname)
    {
        return Err(RANGE);
    }
    Ok(word)
}

#[test]
fn bootstrap_flags_require_the_conditional_multiline_policy() {
    use slug_build_api_v2::{RetainedArgsRecipe, RetainedParamFileFormat, RetainedSpawnParamFilePolicy};
    let check = |format, policy| {
        bootstrap_flags(&RetainedSpawnArgsSnapshot::new(
            RetainedArgsRecipe::new(Vec::new(), format),
            policy,
        ))
    };
    let conditional = Some(RetainedSpawnParamFilePolicy::new("@%s", false));
    let multiline = RetainedParamFileFormat::Multiline;
    assert!(check(multiline, conditional.clone()));
    assert!(!check(RetainedParamFileFormat::Shell, conditional));
    assert!(!check(multiline, None));
    assert!(!check(multiline, Some(RetainedSpawnParamFilePolicy::new("@%s", true))));
    assert!(!check(multiline, Some(RetainedSpawnParamFilePolicy::new("--flags=%s", false))));
}

#[test]
fn bootstrap_script_requires_the_exact_executable_source_symlink() {
    use std::sync::Arc;
    use slug_analysis_v2::{ConfigurationKey, ConfiguredActionOwnerContext, ConfiguredNodeResult};
    use slug_build_api_v2::{
        ActionSpec, DerivedArtifactRoot, ProviderCollection, RunfilesPackageDepset, SymlinkSpec, SymlinkTarget,
    };
    use slug_configuration_v2::SlugConfiguration;
    use slug_configuration_v2::native::host::{AutoCpuToken, HostConversionInputs, HostPathFlavor};
    use slug_identity_v2::CanonicalLabel;

    let parse = |label: &str| CanonicalLabel::parse(label).unwrap();
    let host = HostConversionInputs::new(
        Some(AutoCpuToken::K8), Some(HostPathFlavor::Unix), None, Arc::from([]), Arc::from([]),
    ).unwrap();
    let config = SlugConfiguration::default_target(&host).unwrap();
    let root = DerivedArtifactRoot::bin(config.clone()).unwrap();
    let key = ConfiguredTargetKey::new(
        parse("@@rules_rust+//util/process_wrapper:bootstrap_process_wrapper"),
        ConfigurationKey::from_slug(config),
    );
    let output = ActionOutput::new(root.clone(), "external/rules_rust+/util/process_wrapper/bootstrap_process_wrapper.sh", ActionOutputKind::File);
    let script = AnalysisArtifact::Derived { owner: key.artifact_owner(), output: output.clone() };
    let link = |label, require_executable| ActionSpec::symlink(SymlinkSpec::new(
        output.clone(), SymlinkTarget::Artifact {
            input: AnalysisArtifact::Source(parse(label)), require_executable, use_exec_root_for_source: false,
        }, None::<&str>,
    ));
    let source = "@@rules_rust+//util/process_wrapper/private:process_wrapper.sh";
    let context = ConfiguredActionOwnerContext::unresolved_default(key.clone()).unwrap();
    let node = ConfiguredNodeResult::new_rule(
        key.clone(), ProviderCollection::from_values(Vec::new(), false).unwrap(), None, RunfilesPackageDepset::empty(),
    ).with_action_specs(
        vec![link(source, true), link(source, false), link("@@rules_rust+//util/process_wrapper:private/process_wrapper.sh", true)],
        vec![Arc::new(context)],
    ).unwrap();
    let check = |action: usize, slot, file: &AnalysisArtifact, word: &str, work: &mut usize| {
        let mut producers = Producers::new();
        producers.insert((key.artifact_owner(), &output), super::Producer {
            ordinal: 1, slot, declaration: &node.actions()[action],
        });
        bootstrap_script(file, word, &producers, work)
            .map(|slot| (slot.producer, slot.output.shares_backing_with(&output)))
    };
    let mut work = VISITS;
    assert_eq!(check(0, 0, &script, output.path(), &mut work), Ok((1, true)));
    let spent = VISITS - work;
    assert_eq!(check(0, 0, &script, output.path(), &mut (spent - 1)), Err(LIMIT));
    assert_eq!(check(0, 0, &script, "bootstrap_process_wrapper.sh", &mut work), Err(FIELD));
    for (action, slot) in [(1, 0), (2, 0), (0, 1)] {
        assert_eq!(check(action, slot, &script, output.path(), &mut work), Err(PRODUCER));
    }
    let lookalike = AnalysisArtifact::Derived {
        owner: key.artifact_owner(), output: ActionOutput::new(root, output.root_relative_path(), ActionOutputKind::File),
    };
    assert_eq!(check(0, 0, &lookalike, output.path(), &mut work), Err(PRODUCER));
}

#[test]
fn sysroot_donor_requires_the_selected_generated_file_write_even_without_spawn_input() {
    use std::collections::BTreeMap;
    use std::sync::Arc;

    use slug_analysis_v2::ConfigurationKey;
    use slug_analysis_v2::ConfiguredActionAspectProvenance;
    use slug_analysis_v2::ConfiguredActionOwnerContext;
    use slug_analysis_v2::ConfiguredExecGroup;
    use slug_analysis_v2::ConfiguredNodeResult;
    use slug_analysis_v2::PlatformSemanticFact;
    use slug_build_api_v2::ActionOutput;
    use slug_build_api_v2::ActionSpec;
    use slug_build_api_v2::AnalysisValue;
    use slug_build_api_v2::DerivedArtifactRoot;
    use slug_build_api_v2::ProviderCollection;
    use slug_build_api_v2::ProviderIdentity;
    use slug_build_api_v2::ProviderOccurrence;
    use slug_build_api_v2::RunfilesPackageDepset;
    use slug_configuration_v2::SlugConfiguration;
    use slug_configuration_v2::native::host::ActionEnvironmentHost;
    use slug_configuration_v2::native::host::ActionEnvironmentHostOs;
    use slug_configuration_v2::native::host::AutoCpuToken;
    use slug_configuration_v2::native::host::HostConversionInputs;
    use slug_configuration_v2::native::host::HostPathFlavor;
    use slug_identity_v2::CanonicalLabel;

    let mut work = VISITS;
    let host = HostConversionInputs::new(
        Some(AutoCpuToken::K8),
        Some(HostPathFlavor::Unix),
        None,
        Arc::from([]),
        Arc::from([]),
    )
    .unwrap()
    .with_action_environment_host(ActionEnvironmentHost::without_environment(
        ActionEnvironmentHostOs::Linux,
    ));
    let config = SlugConfiguration::default_target(&host).unwrap();
    let root = DerivedArtifactRoot::bin(config.clone()).unwrap();
    let key = |name| {
        ConfiguredTargetKey::new(
            CanonicalLabel::parse(name).unwrap(),
            ConfigurationKey::from_slug(config.clone()),
        )
    };
    let implementation = key("@@//sdk:impl");
    let output = ActionOutput::new(root.clone(), "sdk/root.marker", ActionOutputKind::File);
    let compiler_output = ActionOutput::new(root, "sdk/bin/rustc", ActionOutputKind::File);
    let compiler = AnalysisArtifact::Derived { owner: implementation.artifact_owner(), output: compiler_output.clone() };
    let foreign_compiler = AnalysisArtifact::Derived { owner: key("@@//sdk:foreign").artifact_owner(), output: compiler_output.clone() };
    let artifact = |owner: &ConfiguredTargetKey| AnalysisArtifact::Derived {
        owner: owner.artifact_owner(),
        output: output.clone(),
    };
    let anchor = artifact(&implementation);
    let foreign = artifact(&key("@@//sdk:foreign"));
    assert_eq!(foreign.path(), anchor.path());
    let selection = |enabled, file, rustc| {
        ConfiguredToolchainSelection::new(
            key("@@//sdk:declaration").label().clone(),
            key("@@//sdk:alias"),
            implementation.clone(),
            ProviderOccurrence::new(
                ProviderIdentity::builtin("ToolchainInfo"),
                [
                    (
                        "_toolchain_generated_sysroot",
                        AnalysisValue::boolean(enabled),
                    ),
                    ("sysroot_anchor", AnalysisValue::artifact(file)),
                    ("rustc", AnalysisValue::artifact(rustc)),
                ],
            ),
        )
    };
    let good = selection(true, anchor.clone(), compiler.clone());
    assert_eq!(selected_anchor(&good, &mut work), Ok(&anchor));
    assert_eq!(
        selected_anchor(&selection(false, anchor.clone(), compiler.clone()), &mut work),
        Err(FIELD)
    );
    assert_eq!(
        selected_anchor(&selection(true, foreign.clone(), compiler.clone()), &mut work),
        Err(FIELD)
    );

    let (compiler_owner, selected_output) = selected_compiler(&good, &anchor, &mut work).unwrap();
    assert!(selected_output.shares_backing_with(&compiler_output));
    assert_eq!(selected_compiler(&selection(true, anchor.clone(), foreign_compiler.clone()), &anchor, &mut work), Err(FIELD));
    use slug_build_api_v2::{RetainedScalarArg, SymlinkSpec, SymlinkTarget};
    let launch = |file| [
        RetainedArgCall::Scalar(RetainedScalarArg::new(None::<&str>, RetainedScalarValue::String("--".into()), None::<&str>)),
        RetainedArgCall::Scalar(RetainedScalarArg::new(None::<&str>, RetainedScalarValue::Artifact(file), None::<&str>)),
    ];
    let argv = vec!["wrapper".into(), "--arg-file".into(), "flags".into(), "--".into(), compiler_output.path().to_owned(), "root.rs".into()];
    let wrapped = CompilerLaunch::Wrapped(5);
    assert_eq!(compiler_launch_word(&launch(compiler.clone()), &argv, &[1,3,5,6], wrapped, compiler_owner, selected_output), Ok(4));
    assert_eq!(compiler_launch_word(&launch(foreign_compiler.clone()), &argv, &[1,3,5,6], wrapped, compiler_owner, selected_output), Err(FIELD));
    assert_eq!(compiler_launch_word(&launch(compiler.clone()), &argv, &[1,3,5,6], CompilerLaunch::Wrapped(6), compiler_owner, selected_output), Err(RANGE));
    let mut wrong_argv = argv.clone();
    wrong_argv[4].push_str("-foreign");
    assert_eq!(compiler_launch_word(&launch(compiler.clone()), &wrong_argv, &[1,3,5,6], wrapped, compiler_owner, selected_output), Err(RANGE));
    // The script itself is checked separately against its exact declaration.
    let script = AnalysisArtifact::Source(CanonicalLabel::parse("@@//:placeholder").unwrap());
    let bootstrap = CompilerLaunch::Bootstrap(&script);
    let unwrapped = ["script", "--", compiler_output.path(), "root.rs"].map(str::to_owned);
    let check = |file, ends: &[usize], route| {
        compiler_launch_word(&launch(file), &unwrapped, ends, route, compiler_owner, selected_output)
    };
    assert_eq!(check(compiler.clone(), &[1, 3, 4], bootstrap), Ok(2));
    assert_eq!(check(foreign_compiler, &[1, 3, 4], bootstrap), Err(FIELD));
    assert_eq!(check(compiler.clone(), &[1, 3, 4], CompilerLaunch::Wrapped(3)), Err(RANGE));
    for ends in [&[1, 1, 3, 4][..], &[1, 2, 4], &[1, 3, 3]] {
        assert_eq!(check(compiler.clone(), ends, bootstrap), Err(RANGE));
    }

    let context = ConfiguredActionOwnerContext::new(
        implementation.clone(),
        ConfiguredExecGroup::Default,
        ConfiguredTargetKey::new(
            CanonicalLabel::parse("@@//:exec").unwrap(),
            ConfigurationKey::from_slug(config.to_exec().unwrap()),
        ),
        PlatformSemanticFact {
            exec_properties: Arc::from([]),
            missing_toolchain_error: None,
        },
        &BTreeMap::new(),
        &BTreeMap::new(),
        Vec::new(),
        None,
        ConfiguredActionAspectProvenance::Absent,
    )
    .unwrap();
    let node = ConfiguredNodeResult::new_rule(
        implementation.clone(),
        ProviderCollection::from_values(Vec::new(), false).unwrap(),
        None,
        RunfilesPackageDepset::empty(),
    )
    .with_action_specs(
        vec![ActionSpec::new(
            ActionKind::Write {
                content: "anchor".into(),
                is_executable: false,
            },
            "FileWrite",
            vec![output],
        ), ActionSpec::symlink(SymlinkSpec::new(compiler_output.clone(), SymlinkTarget::Artifact {
            input: AnalysisArtifact::Source(CanonicalLabel::parse("@@//sdk:real-rustc").unwrap()),
            require_executable: true, use_exec_root_for_source: false,
        }, None::<&str>))],
        vec![Arc::new(context)],
    )
    .unwrap();
    let declaration = &node.actions()[0];
    let mut catalog = Producers::new();
    assert_eq!(
        anchor_coordinate(&anchor, &catalog, &mut work),
        Err(PRODUCER)
    );
    let row = |slot| super::Producer {
        declaration,
        ordinal: 37,
        slot,
    };
    let catalog_key = (implementation.artifact_owner(), &declaration.outputs()[0]);
    catalog.insert(catalog_key.clone(), row(1));
    assert_eq!(
        anchor_coordinate(&anchor, &catalog, &mut work),
        Err("rustc_sysroot_producer_not_file_write")
    );
    catalog.insert(catalog_key, row(0));
    assert_eq!(anchor_coordinate(&anchor, &catalog, &mut work), Ok([37, 0]));
    assert_eq!(
        anchor_coordinate(&foreign, &catalog, &mut work),
        Err(PRODUCER)
    );

    assert_eq!(compiler_coordinate(compiler_owner, selected_output, &catalog, &mut work), Err(PRODUCER));
    let compiler_action = &node.actions()[1];
    let compiler_key = (implementation.artifact_owner(), &compiler_action.outputs()[0]);
    catalog.insert(compiler_key.clone(), super::Producer { declaration: compiler_action, ordinal: 38, slot: 1 });
    assert_eq!(compiler_coordinate(compiler_owner, selected_output, &catalog, &mut work), Err(PRODUCER));
    catalog.insert(compiler_key, super::Producer { declaration: compiler_action, ordinal: 38, slot: 0 });
    assert_eq!(compiler_coordinate(compiler_owner, selected_output, &catalog, &mut work), Ok([38, 0]));

    let exact = format!("--sysroot={}", anchor.dirname());
    let words = [exact.clone()];
    assert_eq!(
        checked_sysroot_word(&anchor, &words, &mut work),
        Ok(exact.as_str())
    );
    assert_eq!(
        checked_sysroot_word(&anchor, &[format!("{exact}-foreign")], &mut work),
        Err(RANGE)
    );
    assert_eq!(
        checked_sysroot_word(&anchor, &[exact.clone(), exact], &mut work),
        Err(RANGE)
    );
}
