//! Same-render proof of the pinned rules_rust sysroot path donor.

use slug_analysis_v2::ConfiguredAction;
use slug_analysis_v2::ConfiguredActionView;
use slug_analysis_v2::ConfiguredTargetKey;
use slug_analysis_v2::ConfiguredToolchainSelection;
use slug_build_api_v2::ActionKind;
use slug_build_api_v2::ActionOutputKind;
use slug_build_api_v2::AnalysisArtifact;
use slug_build_api_v2::AnalysisConfiguredTargetKey;
use slug_build_api_v2::AnalysisValueKind;
use slug_build_api_v2::RetainedArgCall;
use slug_build_api_v2::RetainedArgsInputs;
use slug_build_api_v2::RetainedCommandLineSegment;
use slug_build_api_v2::RetainedVectorOptions;
use slug_build_api_v2::RetainedVectorSource;
use slug_build_api_v2::analysis_value::owner_witness::WitnessBudget;
use slug_build_api_v2::analysis_value::owner_witness::WitnessError;
use slug_build_api_v2::analysis_value::owner_witness::WitnessWriter;

use super::MAX_PATH_BYTES;
use super::Producers;
use super::RustcRenderedCalls;
use super::label_components;
use super::rust_dirname_owner::selected_rust_toolchain;
use super::rustc_contributors::output_coordinate;
use super::rustc_mapper::MAX_MAPPER_SOURCE_ROWS;
use super::rustc_mapper::PinnedFileMapper;
use super::rustc_mapper::pinned_file_mapper;
use super::rustc_parameter_words;

const SHAPE: &str = "rustc_sysroot_registration";
const FIELD: &str = "rustc_sysroot_selected_anchor";
const PRODUCER: &str = "rustc_sysroot_producer_missing";
const RANGE: &str = "rustc_sysroot_rendered_word";
const LIMIT: &str = "rustc_sysroot_limit";
const VISITS: usize = 4096;

pub(super) struct SysrootDonor<'a> {
    pub(super) call: [usize; 2],
    row: usize,
    selected: &'a ConfiguredToolchainSelection,
    anchor: &'a AnalysisArtifact,
    registration: Option<&'a str>,
    work: usize,
}

pub(super) struct ProvedSysrootDonor<'a> {
    pub(super) anchor: &'a AnalysisArtifact,
    pub(super) producer: [u16; 2],
    pub(super) positions: [usize; 6],
    pub(super) digest: [u8; 32],
    row: usize,
}

impl<'a> SysrootDonor<'a> {
    pub(super) fn admit(action: &'a ConfiguredAction) -> Result<Self, &'static str> {
        let spawn = action.spawn_spec().ok_or(SHAPE)?;
        let context = action.context().toolchain().ok_or(FIELD)?;
        let mut work = VISITS;
        let (row, toolchain) =
            selected_rust_toolchain(context.rows(), &mut work).map_err(|_| FIELD)?;
        let selected = toolchain.selected().ok_or(FIELD)?;
        let anchor = selected_anchor(selected, &mut work)?;
        let AnalysisArtifact::Derived { output, .. } = anchor else {
            return Err(FIELD);
        };
        let mut found = None;
        for (segment, args) in spawn.command_line().segments().iter().enumerate() {
            charge(&mut work, 1)?;
            let RetainedCommandLineSegment::ArgsSnapshot(args) = args else {
                continue;
            };
            for (call, operation) in args.recipe().calls().iter().enumerate() {
                charge(&mut work, 1)?;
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
                    || !owner_matches(owner, selected.actual_implementation(), &mut work)?
                {
                    return Err(FIELD);
                }
                charge(&mut work, MAX_MAPPER_SOURCE_ROWS)?;
                if pinned_file_mapper(mapper.published_callable())
                    != Some(PinnedFileMapper::Dirname)
                {
                    return Err(SHAPE);
                }
                found = Some(([segment, call], registration_location.as_deref()));
            }
        }
        let (call, registration) = found.ok_or(SHAPE)?;
        Ok(Self {
            call,
            row,
            selected,
            anchor,
            registration,
            work,
        })
    }

    pub(super) fn prove(
        self,
        rendered: &RustcRenderedCalls<'_>,
        range: Option<std::ops::Range<usize>>,
        producers: &Producers<'_>,
    ) -> Result<serde_json::Value, &'static str> {
        let proof = self.prove_typed(rendered, range, producers)?;
        Ok(serde_json::json!({
            "status": "proved", "role": "selected_toolchain_path_donor",
            "positions": proof.positions, "producer": proof.producer, "toolchain_row": proof.row,
            "sha256": hex::encode(proof.digest),
        }))
    }

    pub(super) fn prove_typed(
        mut self,
        rendered: &RustcRenderedCalls<'_>,
        range: Option<std::ops::Range<usize>>,
        producers: &Producers<'_>,
    ) -> Result<ProvedSysrootDonor<'a>, &'static str> {
        let producer = anchor_coordinate(self.anchor, producers, &mut self.work)?;
        let range = range.ok_or(RANGE)?;
        let (lines, words) = rustc_parameter_words(
            rendered.observed.argv(),
            rendered.observed.segment_ends(),
            rendered.parameter,
            self.call[0],
            range.clone(),
        )?;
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
                b"slug-rustc-selected-toolchain-sysroot-donor-v1",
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
            wire.text(&rendered.parameter.path)?;
            wire.text(&rendered.parameter.digest)?;
            wire.text(&rendered.parameter.argv_sha256)?;
            wire.text(word)?;
            Ok::<_, WitnessError>(wire.finish())
        })()
        .map_err(|_| LIMIT)?;
        Ok(ProvedSysrootDonor { anchor: self.anchor, producer, positions, digest, row: self.row })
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
    let output = ActionOutput::new(root, "sdk/root.marker", ActionOutputKind::File);
    let artifact = |owner: &ConfiguredTargetKey| AnalysisArtifact::Derived {
        owner: owner.artifact_owner(),
        output: output.clone(),
    };
    let anchor = artifact(&implementation);
    let foreign = artifact(&key("@@//sdk:foreign"));
    assert_eq!(foreign.path(), anchor.path());
    let selection = |enabled, file| {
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
                ],
            ),
        )
    };
    let good = selection(true, anchor.clone());
    assert_eq!(selected_anchor(&good, &mut work), Ok(&anchor));
    assert_eq!(
        selected_anchor(&selection(false, anchor.clone()), &mut work),
        Err(FIELD)
    );
    assert_eq!(
        selected_anchor(&selection(true, foreign.clone()), &mut work),
        Err(FIELD)
    );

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
        )],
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
