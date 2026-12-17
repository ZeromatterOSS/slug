//! Opt-in contributor coordinates for the selected release Rustc mapper.

use std::cmp::Ordering;
use std::mem::size_of;

use compact_str::CompactString;
use serde_json::Value;
use serde_json::json;
use sha2::Digest;
use sha2::Sha256;
use slug_build_api_v2::ActionOutput;
use slug_build_api_v2::ActionOutputKind;
use slug_build_api_v2::AnalysisArtifact;
use slug_build_api_v2::AnalysisConfiguredTargetKey;
use slug_build_api_v2::AnalysisValue;
use slug_build_api_v2::AnalysisValueKind;
use slug_build_api_v2::ProviderOccurrence;
use slug_build_api_v2::PublishedNode;
use slug_build_api_v2::RetainedArgCall;
use slug_build_api_v2::RetainedCommandLine;
use slug_build_api_v2::RetainedCommandLineSegment;
use slug_identity_v2::CanonicalLabel;
use slug_query_v2::receipt::GraphReceiptDigest;
use slug_query_v2::receipt::GraphReceiptError;
use slug_query_v2::receipt::GraphReceiptLimit;
use slug_query_v2::receipt::GraphReceiptLimits;
use slug_query_v2::receipt::GraphReceiptVerb;
use slug_query_v2::receipt::GraphReceiptWriter;

use super::DeclaredSpawnRole;
use super::MAX_ACTIONS;
use super::MAX_OUTPUTS;
use super::MAX_PATH_BYTES;
use super::Producer;
use super::Producers;

// This optional fixture proof has its own bounded scratch. The ordinary
// declarations and render receipt never borrow from this observation.
const MAX_CONTRIBUTORS: usize = 4096;
const MAX_GROUP_WORK: usize = 2_000_000;
const MAX_GROUP_TEXT: usize = 1 << 20;
const MAX_SCRATCH: usize = 128 << 10;
const MAGIC: &[u8; 8] = b"SLUGDS\x01\0";
const HEADER_BYTES: usize = 12;
const ROW_BYTES: usize = 6;
const PREFIX: &[u8] = b"-Ldependency=";

/// Exact regular generated File membership for one admitted Spawn.
/// The caller binds its action and captures only committed declaration member rows.
pub(super) struct InputRoles {
    coordinates: starlark_map::reversible_index::ReversibleIndex<[u16; 2], 2, 4>,
    work: usize,
}

impl InputRoles {
    const CAPACITY: usize = 8192;
    const STORAGE: usize = 192 << 10;
    const WORK: usize = 131_072;
    const LIMIT: &'static str = "rustc_cache_input_role_limit";

    pub(super) fn new() -> Result<Self, &'static str> {
        Self::with_limits(Self::CAPACITY, Self::WORK, Self::STORAGE)
    }

    fn with_limits(capacity: usize, mut work: usize, bytes: usize) -> Result<Self, &'static str> {
        use starlark_map::reversible_index::ReversibleIndex;

        let (setup, storage) =
            ReversibleIndex::<[u16; 2], 2, 4>::quote(capacity).ok_or(Self::LIMIT)?;
        if storage
            .checked_add(size_of::<Self>())
            .is_none_or(|storage| storage > bytes)
        {
            return Err(Self::LIMIT);
        }
        Self::charge(&mut work, setup)?;
        let coordinates = ReversibleIndex::try_new(capacity).ok_or(Self::LIMIT)?;
        Ok(Self { coordinates, work })
    }

    fn charge(work: &mut usize, units: usize) -> Result<(), &'static str> {
        *work = work.checked_sub(units).ok_or(Self::LIMIT)?;
        Ok(())
    }

    fn key(
        role: DeclaredSpawnRole,
        [producer, output]: [u16; 2],
    ) -> Result<[u16; 2], &'static str> {
        const ROLE_SHIFT: u32 = 14;
        const _: () = assert!(MAX_ACTIONS <= 1 << ROLE_SHIFT);
        if usize::from(producer) >= MAX_ACTIONS || usize::from(output) >= MAX_OUTPUTS {
            return Err("rustc_cache_input_declaration");
        }
        let role: u16 = match role {
            DeclaredSpawnRole::Input => 0,
            DeclaredSpawnRole::Tool => 1,
            DeclaredSpawnRole::Executable => 2,
        };
        Ok([producer | (role << ROLE_SHIFT), output])
    }

    pub(super) fn record(
        &mut self,
        role: DeclaredSpawnRole,
        coordinate: [u16; 2],
    ) -> Result<(), &'static str> {
        use starlark_map::Hashed;
        use starlark_map::reversible_index::Entry;

        Self::charge(&mut self.work, 1)?;
        let coordinate = Self::key(role, coordinate)?;
        if let Entry::Vacant(entry) = self
            .coordinates
            .entry(Hashed::new(coordinate), || Self::charge(&mut self.work, 1))?
        {
            entry
                .insert(|| Self::charge(&mut self.work, 2))?
                .ok_or(Self::LIMIT)?;
        }
        Ok(())
    }

    fn contains(
        &mut self,
        role: DeclaredSpawnRole,
        coordinate: [u16; 2],
    ) -> Result<bool, &'static str> {
        use starlark_map::Hashed;

        Self::charge(&mut self.work, 1)?;
        let key = Self::key(role, coordinate)?;
        self.coordinates
            .find(Hashed::new(key).as_ref(), || {
                Self::charge(&mut self.work, 1)
            })
            .map(|position| position.is_some())
    }

    pub(super) fn matches_source(
        &mut self,
        expected: &CanonicalLabel,
        declared: &CanonicalLabel,
    ) -> Result<bool, &'static str> {
        let ([repo, package, target], mapping) =
            super::super::configured_receipt::label_components(expected);
        let bytes = [repo, package, target]
            .into_iter()
            .chain(mapping)
            .try_fold(0usize, |bytes, part| {
                bytes
                    .checked_add(part.len())
                    .filter(|&sum| sum <= MAX_PATH_BYTES)
            })
            .ok_or(Self::LIMIT)?;
        // A comparison cannot inspect more text than the length of the expected
        // key. The label borrows the same immutable pieces the writer consumed.
        Self::charge(&mut self.work, 4 + bytes.div_ceil(64))?;
        Ok(expected == declared)
    }

    pub(super) fn require(&mut self, coordinate: [u16; 2]) -> Result<(), &'static str> {
        self.contains(DeclaredSpawnRole::Input, coordinate)?
            .then_some(())
            .ok_or("rustc_cache_contributor_missing_spawn_input")
    }
}

pub(super) fn select_wrapper_arg_files(
    command: &RetainedCommandLine,
) -> Result<(u32, &slug_build_api_v2::AnalysisDepset, usize), GraphReceiptError> {
    use GraphReceiptError::Unsupported;

    const MAX_WRAPPER_CALLS: usize = 128;
    const SHAPE: GraphReceiptError = Unsupported("rustc_arg_file_shape");
    let Some(RetainedCommandLineSegment::ArgsSnapshot(wrapper)) = command.segments().first() else {
        return Err(SHAPE);
    };
    let calls = wrapper.recipe().calls();
    if wrapper.param_file().is_some() || calls.len() > MAX_WRAPPER_CALLS {
        return Err(SHAPE);
    }
    let mut selected = None;
    for (call, operation) in calls.iter().enumerate() {
        let vector = match operation {
            RetainedArgCall::AddAll(vector) | RetainedArgCall::AddJoined(vector) => vector,
            RetainedArgCall::Scalar(_) => continue,
        };
        let options = vector.options();
        if options.before_each.as_deref() != Some("--arg-file") {
            continue;
        }
        if selected.is_some()
            || !matches!(operation, RetainedArgCall::AddAll(_))
            || options.arg_name.is_some()
            || options.format_each.is_some()
            || options.join_with.is_some()
            || options.format_joined.is_some()
            || options.terminate_with.is_some()
            || options.uniquify
            || !options.omit_if_empty
            || !options.expand_directories
        {
            return Err(SHAPE);
        }
        let files = vector
            .source()
            .authored_file_depset()
            .ok_or(Unsupported("rustc_arg_file_origin"))?;
        selected = Some((call as u32, files));
    }
    let (call, files) = selected.ok_or(SHAPE)?;
    Ok((call, files, calls.len()))
}

/// Prove the ordered File DAG in the pinned Rustc process-wrapper segment.
pub(super) fn wrapper_arg_files(
    command: &RetainedCommandLine,
    action: u32,
    declarations: &[u8; 32],
    producers: &Producers<'_>,
    inputs: &mut InputRoles,
) -> Result<([u32; 2], GraphReceiptDigest), GraphReceiptError> {
    use GraphReceiptError::Unsupported;

    let (call, files, calls) = select_wrapper_arg_files(command)?;
    let (definition_setup, _) = super::plain_file_owner::definition_scratch()?;
    let mut writer = GraphReceiptWriter::new(
        GraphReceiptVerb::Aquery,
        "rustc_wrapper_arg_files_v1",
        GraphReceiptLimits::new(1, 8192, 128 << 10, 16),
    )?;
    writer.record(1, |row| {
        row.charge_shape_visits(calls + definition_setup)?;
        row.field(1, |value| value.bytes(declarations))?;
        row.field(2, |value| value.u32(action))?;
        row.field(3, |value| value.bytes_parts([&0u32.to_be_bytes(), &call.to_be_bytes()]))?;
        row.field(4, |value| {
            super::plain_file_owner::write_definitions(value, files.node_identity(), |value, file| {
                let AnalysisArtifact::Derived { output, .. } = file else {
                    return Err(Unsupported("rustc_arg_file_not_generated_file"));
                };
                if output.kind() != ActionOutputKind::File {
                    return Err(Unsupported("rustc_arg_file_not_generated_file"));
                }
                let (producer, cooutput) = super::declared_artifact_coordinate(producers, file)
                    .ok_or(Unsupported("rustc_arg_file_producer"))?;
                let producer = u16::try_from(producer)
                    .map_err(|_| GraphReceiptError::Limit(GraphReceiptLimit::Rows))?;
                let cooutput = u16::try_from(cooutput)
                    .map_err(|_| GraphReceiptError::Limit(GraphReceiptLimit::Rows))?;
                inputs.require([producer, cooutput]).map_err(Unsupported)?;
                value.bytes_parts([&producer.to_be_bytes(), &cooutput.to_be_bytes()])
            })
        })
    })?;
    Ok(([0, call], writer.finish()?))
}

#[test]
fn cache_rustc_role_index_checks_exact_output_slot_and_refuses_atomically() {
    use starlark_map::reversible_index::ReversibleIndex;

    let (setup, storage) = ReversibleIndex::<[u16; 2], 2, 4>::quote(1).unwrap();
    let bytes = storage + size_of::<InputRoles>();
    let key = [42, 2];
    assert!(InputRoles::with_limits(1, setup + 4, bytes - 1).is_err());
    let mut unfilled = InputRoles::with_limits(1, setup + 3, bytes).unwrap();
    assert_eq!(
        unfilled.record(DeclaredSpawnRole::Input, key),
        Err(InputRoles::LIMIT)
    );
    assert_eq!(unfilled.coordinates.len(), 0);
    let mut exact = InputRoles::with_limits(1, setup + 4 + 2, bytes).unwrap();
    exact.record(DeclaredSpawnRole::Input, key).unwrap();
    exact.require(key).unwrap();
    assert_eq!(exact.work, 0);
    let mut roles = InputRoles::with_limits(1, setup + 64, bytes).unwrap();
    roles.record(DeclaredSpawnRole::Input, key).unwrap();
    roles.record(DeclaredSpawnRole::Input, key).unwrap();
    assert_eq!(
        roles.record(DeclaredSpawnRole::Input, [42, 3]),
        Err(InputRoles::LIMIT)
    );
    assert_eq!(roles.coordinates.len(), 1);
    assert_eq!(
        roles.require([42, 3]),
        Err("rustc_cache_contributor_missing_spawn_input")
    );
    roles.require(key).unwrap();
}

#[test]
fn declared_rustc_roles_preserve_packed_role_and_output_slot() {
    let mut roles = InputRoles::new().unwrap();
    let key = [(MAX_ACTIONS - 1) as u16, (MAX_OUTPUTS - 1) as u16];
    roles.record(DeclaredSpawnRole::Tool, key).unwrap();
    assert_eq!(roles.contains(DeclaredSpawnRole::Tool, key), Ok(true));
    assert_eq!(
        roles.contains(DeclaredSpawnRole::Executable, key),
        Ok(false)
    );
    assert_eq!(
        roles.require(key),
        Err("rustc_cache_contributor_missing_spawn_input")
    );
    assert_eq!(
        roles.record(DeclaredSpawnRole::Input, [u16::MAX, key[1]]),
        Err("rustc_cache_input_declaration"),
    );
    assert_eq!(
        roles.record(DeclaredSpawnRole::Input, [key[0], u16::MAX]),
        Err("rustc_cache_input_declaration"),
    );
    let other_slot = [key[0], key[1] - 1];
    roles.record(DeclaredSpawnRole::Input, other_slot).unwrap();
    assert_eq!(roles.require(other_slot), Ok(()));
    assert_eq!(
        roles.require(key),
        Err("rustc_cache_contributor_missing_spawn_input")
    );
    roles.record(DeclaredSpawnRole::Input, key).unwrap();
    assert_eq!(roles.require(key), Ok(()));
}

#[derive(Clone, Copy)]
#[repr(u8)]
pub(super) enum CrateInputRole {
    Output,
    MetadataCooutput,
    MetadataSibling,
}

pub(super) struct InputRoleWriter {
    hash: Sha256,
    counts: [u16; 3],
}

#[derive(Clone, Copy)]
pub(super) struct InputRoleEvidence {
    pub(super) sha256: [u8; 32],
    pub(super) counts: [u16; 3],
}

impl InputRoleWriter {
    pub(super) fn new() -> Self {
        let mut hash = Sha256::new();
        hash.update(b"slug-rustc-cache-declared-crate-input-v1\0");
        Self {
            hash,
            counts: [0; 3],
        }
    }

    pub(super) fn record(&mut self, path_operand: [u16; 2], input: [u16; 2], role: CrateInputRole) {
        self.hash.update([role as u8]);
        for field in path_operand.into_iter().chain(input) {
            self.hash.update(field.to_be_bytes());
        }
        self.counts[role as usize] += 1;
    }

    pub(super) fn finish(self) -> InputRoleEvidence {
        InputRoleEvidence {
            sha256: self.hash.finalize().into(),
            counts: self.counts,
        }
    }
}

pub(super) fn output_coordinate(
    producer: &Producer<'_>,
    artifact: &ActionOutput,
) -> Result<[u16; 2], &'static str> {
    if producer.ordinal as usize >= MAX_ACTIONS
        || producer.slot as usize >= MAX_OUTPUTS
        || producer.declaration.outputs().get(producer.slot as usize) != Some(artifact)
    {
        return Err("rustc_contributor_producer");
    }
    Ok([producer.ordinal as u16, producer.slot as u16])
}

fn metadata_role(
    output: [u16; 2],
    metadata: [u16; 2],
    mnemonic: &str,
) -> Result<CrateInputRole, &'static str> {
    match mnemonic {
        "Rustc" if output[0] == metadata[0] && output[1] != metadata[1] => {
            Ok(CrateInputRole::MetadataCooutput)
        }
        "RustcMetadata" if output[0] != metadata[0] => Ok(CrateInputRole::MetadataSibling),
        _ => Err("rustc_cache_metadata_producer"),
    }
}

pub(super) fn cache_metadata_input<'a>(
    crate_info: &'a ProviderOccurrence,
    path_owner: &AnalysisConfiguredTargetKey,
    path_operand: [u16; 2],
    producers: &Producers<'_>,
    roles: &mut InputRoles,
    work: &mut usize,
) -> Result<(&'a str, [u16; 2], CrateInputRole), &'static str> {
    let Some(AnalysisValueKind::Artifact(AnalysisArtifact::Derived { owner, output })) =
        crate_info.field("metadata").map(|value| value.kind())
    else {
        return Err("rustc_cache_metadata_field");
    };
    if output.kind() != ActionOutputKind::File || output.path().len() > MAX_PATH_BYTES {
        return Err("rustc_cache_metadata_field");
    }
    // Shared native configuration backing is a cheap hit. An independently
    // allocated key must still compare its exact canonical identity bytes.
    let configuration_bytes = if std::sync::Arc::ptr_eq(
        path_owner.configuration_backing(),
        owner.configuration_backing(),
    ) {
        0
    } else {
        path_owner
            .configuration()
            .len()
            .min(owner.configuration().len())
    };
    debit(
        work,
        1 + output.path().len() + configuration_bytes.div_ceil(256),
    )?;
    if owner != path_owner {
        return Err("rustc_cache_metadata_owner");
    }
    let producer = producers
        .get(&(owner.clone(), output))
        .ok_or("rustc_cache_metadata_producer")?;
    let selected = output_coordinate(producer, output)?;
    let spawn = producer
        .declaration
        .spawn_spec()
        .ok_or("rustc_cache_metadata_producer")?;
    let role = metadata_role(path_operand, selected, spawn.mnemonic())?;
    roles.require(selected).map_err(|reason| {
        if reason == "rustc_cache_contributor_missing_spawn_input" {
            "rustc_cache_metadata_missing_spawn_input"
        } else {
            reason
        }
    })?;
    Ok((output.path(), selected, role))
}

#[test]
fn cache_metadata_cooutput_requires_its_exact_declared_input() {
    use std::sync::Arc;

    use slug_analysis_v2::ConfigurationKey;
    use slug_analysis_v2::ConfiguredActionOwnerContext;
    use slug_analysis_v2::ConfiguredNodeResult;
    use slug_analysis_v2::ConfiguredTargetKey;
    use slug_build_api_v2::ActionSpec;
    use slug_build_api_v2::ArtifactInputs;
    use slug_build_api_v2::DerivedArtifactRoot;
    use slug_build_api_v2::ProviderCollection;
    use slug_build_api_v2::ProviderId;
    use slug_build_api_v2::ProviderIdentity;
    use slug_build_api_v2::RetainedCommandLine;
    use slug_build_api_v2::RetainedSpawnInvocation;
    use slug_build_api_v2::RunfilesPackageDepset;
    use slug_build_api_v2::SpawnExecutable;
    use slug_build_api_v2::SpawnSpec;
    use slug_configuration_v2::HostPathFlavor;
    use slug_configuration_v2::NormalizedBazelPath;
    use slug_configuration_v2::SlugConfiguration;
    use slug_configuration_v2::native::host::AutoCpuToken;
    use slug_configuration_v2::native::host::HostConversionInputs;
    use slug_identity_v2::CanonicalLabel;

    let host = HostConversionInputs::new(
        Some(AutoCpuToken::K8),
        Some(HostPathFlavor::Unix),
        None,
        Arc::from([]),
        Arc::from([]),
    )
    .unwrap();
    let config = SlugConfiguration::default_target(&host).unwrap();
    let root = DerivedArtifactRoot::bin(config.clone()).unwrap();
    let key = ConfiguredTargetKey::new(
        CanonicalLabel::parse("@@//pkg:crate").unwrap(),
        ConfigurationKey::from_slug(config),
    );
    let owner = key.artifact_owner();
    let context = ConfiguredActionOwnerContext::unresolved_default(key.clone()).unwrap();
    let output = ActionOutput::new(root.clone(), "pkg/libcrate.rlib", ActionOutputKind::File);
    let metadata = ActionOutput::new(root, "pkg/libcrate.rmeta", ActionOutputKind::File);
    let spawn = SpawnSpec::new(
        RetainedSpawnInvocation::Executable(SpawnExecutable::Path(
            NormalizedBazelPath::new(HostPathFlavor::Unix, "rustc").unwrap(),
        )),
        RetainedCommandLine::new(Vec::new()),
        ArtifactInputs::new(Vec::new()),
        ArtifactInputs::new(Vec::new()),
        vec![output.clone(), metadata.clone()],
        None,
        Default::default(),
        Default::default(),
        "Rustc",
        None::<&str>,
    );
    let node = ConfiguredNodeResult::new_rule(
        key,
        ProviderCollection::from_values(Vec::new(), false).unwrap(),
        None,
        RunfilesPackageDepset::empty(),
    )
    .with_action_specs(vec![ActionSpec::spawn(spawn)], vec![Arc::new(context)])
    .unwrap();
    let action = &node.actions()[0];
    let ordinal = 37;
    let capture = |source_root| super::DeclaredRustcInputs {
        action,
        ordinal: ordinal as usize,
        roles: None,
        source_root,
        separate_source: false,
        source_refusal: None,
        admitted: false,
    };
    let mut rejected = capture(None);
    assert!(rejected.begin(ordinal as usize + 1, action).is_none());
    assert!(
        rejected
            .begin(ordinal as usize, &(*action).clone())
            .is_none()
    );
    assert!(matches!(
        rejected.finish(),
        Err("rustc_cache_input_declaration")
    ));
    let mut unfinished = capture(None);
    let claimed = unfinished.begin(ordinal as usize, action).unwrap();
    claimed.record(ordinal, 1);
    assert!(matches!(
        unfinished.finish(),
        Err("rustc_cache_input_declaration")
    ));

    let source = CanonicalLabel::parse("@@//pkg:sub/root.rs").unwrap();
    let equal_path = CanonicalLabel::parse("@@//pkg/sub:root.rs").unwrap();
    assert_ne!(source, equal_path);
    assert_eq!(
        AnalysisArtifact::Source(source.clone()).path(),
        AnalysisArtifact::Source(equal_path.clone()).path(),
    );
    let observe_source = |rows: &[(super::ActionInputRole, &CanonicalLabel)]| {
        let mut declared = capture(Some((&source, false)));
        let accepted = declared.begin(ordinal as usize, action).unwrap();
        for &(role, label) in rows {
            accepted.record_source(role, label);
        }
        accepted.admitted = true;
        declared.finish()
    };
    let input = super::ActionInputRole::SpawnInput;
    let tool = super::ActionInputRole::SpawnTool;
    assert!(
        observe_source(&[(
            input,
            &CanonicalLabel::parse("@@//pkg:sub/root.rs").unwrap()
        )])
        .is_ok()
    );
    assert!(matches!(
        observe_source(&[(input, &equal_path), (tool, &source)]),
        Err("rustc_cache_crate_root_missing_declared_source"),
    ));
    assert!(matches!(
        observe_source(&[]),
        Err("rustc_cache_crate_root_missing_declared_source"),
    ));
    let producers: Producers<'_> = action
        .outputs()
        .iter()
        .enumerate()
        .map(|(slot, artifact)| {
            (
                (owner.clone(), artifact),
                Producer {
                    declaration: action,
                    ordinal,
                    slot: slot as u32,
                },
            )
        })
        .collect();
    let crate_info = |selected| {
        ProviderOccurrence::new(
            ProviderIdentity::user(
                ProviderId::new("@@rules_rust+//rust/private:providers.bzl", "CrateInfo").unwrap(),
            ),
            [(
                "metadata",
                AnalysisValue::artifact(AnalysisArtifact::Derived {
                    owner: owner.clone(),
                    output: selected,
                }),
            )],
        )
    };
    let provider = crate_info(metadata.clone());
    let check_wrapper = |roles: &mut InputRoles| {
        use slug_build_api_v2::AnalysisDepset;
        use slug_build_api_v2::AnalysisDepsetGraphInput;
        use slug_build_api_v2::AnalysisDepsetGraphNode;
        use slug_build_api_v2::AnalysisDepsetGraphRow;
        use slug_build_api_v2::AnalysisDepsetOccurrence;
        use slug_build_api_v2::DepsetOrder;
        use slug_build_api_v2::RetainedArgsDepset;
        use slug_build_api_v2::RetainedArgsRecipe;
        use slug_build_api_v2::RetainedParamFileFormat;
        use slug_build_api_v2::RetainedSpawnArgsSnapshot;
        use slug_build_api_v2::RetainedVectorArg;
        use slug_build_api_v2::RetainedVectorOptions;
        use slug_build_api_v2::RetainedVectorSource;

        let node = |depth, slot| {
            AnalysisDepsetGraphNode::new(
                AnalysisDepsetOccurrence::new(),
                DepsetOrder::Default,
                depth,
                AnalysisDepsetGraphRow::Successors(vec![slot]),
            )
            .with_evaluator_file_successors(true)
        };
        let file = AnalysisArtifact::Derived {
            owner: owner.clone(),
            output: metadata.clone(),
        };
        let root = AnalysisDepset::from_local_graph(vec![
            node(1, AnalysisDepsetGraphInput::Direct(AnalysisValue::artifact(file))),
            node(2, AnalysisDepsetGraphInput::Local(0)),
        ]).unwrap().pop().unwrap();
        let source = RetainedVectorSource::from_evaluator_depset(
            RetainedArgsDepset::new(root).unwrap(),
            true,
        );
        let vector = RetainedVectorArg::new(source, RetainedVectorOptions {
            arg_name: None,
            format_each: None,
            before_each: Some("--arg-file".into()),
            join_with: None,
            format_joined: None,
            omit_if_empty: true,
            uniquify: false,
            expand_directories: true,
            terminate_with: None,
        });
        let calls = vec![RetainedArgCall::AddAll(vector)];
        let recipe = RetainedArgsRecipe::new(calls, RetainedParamFileFormat::Shell);
        let wrapper = RetainedSpawnArgsSnapshot::new(recipe, None);
        let command = RetainedCommandLine::new(vec![RetainedCommandLineSegment::ArgsSnapshot(wrapper)]);
        wrapper_arg_files(&command, ordinal, &[0x42; 32], &producers, roles)
    };
    let mut roles = InputRoles::new().unwrap();
    let mut work = 4096;
    let object = [37, 0];
    let selected = [37, 1];
    roles.record(DeclaredSpawnRole::Input, object).unwrap();
    roles.record(DeclaredSpawnRole::Tool, selected).unwrap();
    assert_eq!(
        check_wrapper(&mut roles),
        Err(GraphReceiptError::Unsupported("rustc_cache_contributor_missing_spawn_input")),
    );
    assert!(matches!(
        cache_metadata_input(&provider, &owner, object, &producers, &mut roles, &mut work),
        Err("rustc_cache_metadata_missing_spawn_input"),
    ));
    roles.record(DeclaredSpawnRole::Input, selected).unwrap();
    let (coordinate, proof) = check_wrapper(&mut roles).unwrap();
    assert_eq!(coordinate, [0, 0]);
    assert_eq!(proof.rows, 1);
    assert_eq!(check_wrapper(&mut roles).unwrap().1, proof);
    assert!(matches!(
        cache_metadata_input(&provider, &owner, object, &producers, &mut roles, &mut work),
        Ok((path, [37, 1], CrateInputRole::MetadataCooutput)) if path == metadata.path(),
    ));
    assert!(matches!(
        cache_metadata_input(
            &crate_info(output),
            &owner,
            object,
            &producers,
            &mut roles,
            &mut work
        ),
        Err("rustc_cache_metadata_producer"),
    ));
}

pub(super) struct Projection {
    stream: Vec<u8>,
    contributor_count: usize,
    group_count: usize,
    word_bytes: usize,
    word_digest: [u8; 32],
}

impl Projection {
    pub(super) fn into_group_stream(self) -> Vec<u8> {
        self.stream
    }

    pub(super) fn report(
        &self,
        groups: usize,
        bytes: usize,
        digest: [u8; 32],
    ) -> Result<Value, &'static str> {
        if (groups, bytes, digest) != (self.group_count, self.word_bytes, self.word_digest) {
            return Err("rustc_contributor_range_mismatch");
        }
        let size = self.stream.len();
        let digest = Sha256::digest(&self.stream);
        Ok(json!({
            "status": "observed",
            "scope": "slug_local_declared_producers",
            "contributors": self.contributor_count,
            "directories": self.group_count,
            "group_stream_digest": format!("{digest:x}/{size}"),
        }))
    }
}

pub(super) fn crate_info(input: &AnalysisValue) -> Option<&ProviderOccurrence> {
    let AnalysisValueKind::Provider(provider) = input.kind() else {
        return None;
    };
    let original = provider.original_origin()?;
    if !provider.identity().user_id().is_some_and(|id| {
        id.source_label() == "@@rules_rust+//rust/private:providers.bzl"
            && id.exported_name() == "CrateInfo"
    }) || original.original_slot().is_none()
        || !matches!(original.node(), PublishedNode::Provider(row)
            if row.has_schema && row.identity.as_ref() == provider.identity() && row.files_to_run.is_none())
    {
        return None;
    }
    Some(provider)
}

pub(super) fn observe(
    inputs: &[AnalysisValue],
    mapped: &[CompactString],
    producers: &Producers<'_>,
    mut roles: Option<&mut InputRoles>,
) -> Result<Projection, &'static str> {
    let count = inputs.len();
    if count == 0 || count > MAX_CONTRIBUTORS || count != mapped.len() {
        return Err("rustc_contributor_batch_shape");
    }
    let stream_bytes = HEADER_BYTES + ROW_BYTES * count;
    let mut groups = Vec::new();
    let mut stream = Vec::new();
    if MAX_SCRATCH < stream_bytes + (size_of::<(&str, u16)>() * count) {
        return Err("rustc_contributor_scratch");
    }
    groups
        .try_reserve_exact(count)
        .map_err(|_| "rustc_contributor_scratch")?;
    stream
        .try_reserve_exact(stream_bytes)
        .map_err(|_| "rustc_contributor_scratch")?;
    if MAX_SCRATCH < stream.capacity() + (size_of::<(&str, u16)>() * groups.capacity()) {
        return Err("rustc_contributor_scratch");
    }
    stream.extend_from_slice(MAGIC);
    stream.extend_from_slice(&(count as u16).to_be_bytes());
    stream.extend_from_slice(&[0; 2]);
    let mut word_hash = Sha256::new();
    let mut word_bytes = 0usize;
    let mut total_text = 0usize;
    let mut work = MAX_GROUP_WORK;
    for (input, mapped) in inputs.iter().zip(mapped) {
        let crate_info = crate_info(input).ok_or("rustc_contributor_output")?;
        let Some(AnalysisValueKind::Artifact(AnalysisArtifact::Derived { owner, output })) =
            crate_info.field("output").map(|value| value.kind())
        else {
            return Err("rustc_contributor_output");
        };
        if output.kind() != ActionOutputKind::File || output.path().len() > MAX_PATH_BYTES {
            return Err("rustc_contributor_output");
        }
        let (dirname, _) = output
            .path()
            .rsplit_once('/')
            .ok_or("rustc_contributor_dirname")?;
        total_text = total_text
            .checked_add(dirname.len())
            .filter(|&v| v <= MAX_GROUP_TEXT)
            .ok_or("rustc_contributor_text_limit")?;
        debit(&mut work, 1 + output.path().len())?;
        if dirname.is_empty()
            || !dirname.is_ascii()
            || mapped.as_str() != dirname
            || dirname
                .bytes()
                .any(|byte| matches!(byte, 0 | b'\r' | b'\n'))
        {
            return Err("rustc_contributor_dirname");
        }
        let producer = producers
            .get(&(owner.clone(), output))
            .ok_or("rustc_contributor_producer")?;
        let ordinal = producer.ordinal as usize;
        let raw_slot = producer.slot as usize;
        if ordinal >= MAX_ACTIONS
            || raw_slot >= MAX_OUTPUTS
            || !producer.declaration.spawn_spec().is_some_and(|spec| {
                spec.mnemonic() == "Rustc" && spec.outputs().get(raw_slot) == Some(output)
            })
        {
            return Err("rustc_contributor_producer");
        }
        let coordinate = [ordinal as u16, raw_slot as u16];
        if let Some(roles) = roles.as_deref_mut() {
            roles.require(coordinate)?;
        }
        let (group, is_new) = ordered_word_group(&mut groups, dirname, &mut work)?;
        if is_new {
            word_bytes += PREFIX.len() + dirname.len() + 1;
            if word_bytes > MAX_GROUP_TEXT {
                return Err("rustc_contributor_text_limit");
            }
            word_hash.update(PREFIX);
            word_hash.update(dirname.as_bytes());
            word_hash.update(b"\n");
        }
        stream.extend_from_slice(&(ordinal as u16).to_be_bytes());
        stream.extend_from_slice(&(raw_slot as u16).to_be_bytes());
        stream.extend_from_slice(&group.to_be_bytes());
    }
    let group_count = groups.len();
    stream[10..12].copy_from_slice(&(group_count as u16).to_be_bytes());
    Ok(Projection {
        stream,
        contributor_count: count,
        group_count,
        word_bytes,
        word_digest: word_hash.finalize().into(),
    })
}

pub(super) fn debit(work: &mut usize, amount: usize) -> Result<(), &'static str> {
    *work = work
        .checked_sub(amount)
        .ok_or("rustc_contributor_work_limit")?;
    Ok(())
}

pub(super) fn ordered_word_group<'a>(
    sorted: &mut Vec<(&'a str, u16)>,
    dirname: &'a str,
    work: &mut usize,
) -> Result<(u16, bool), &'static str> {
    let mut lower = 0;
    let mut upper = sorted.len();
    while lower < upper {
        let middle = lower + (upper - lower) / 2;
        let (candidate, ordinal) = sorted[middle];
        debit(work, 1 + candidate.len().min(dirname.len()))?;
        match candidate.cmp(dirname) {
            Ordering::Equal => return Ok((ordinal, false)),
            Ordering::Less => lower = middle + 1,
            Ordering::Greater => upper = middle,
        }
    }
    debit(work, 1 + sorted.len() - lower)?;
    let ordinal = sorted.len() as u16;
    sorted.insert(lower, (dirname, ordinal));
    Ok((ordinal, true))
}

#[test]
fn dirname_groups_keep_first_order_and_refuse_unpaid_insert() {
    let mut groups = Vec::with_capacity(3);
    let mut work = 8;
    assert_eq!(ordered_word_group(&mut groups, "b", &mut work), Ok((0, true)));
    assert_eq!(ordered_word_group(&mut groups, "a", &mut work), Ok((1, true)));
    assert_eq!(ordered_word_group(&mut groups, "b", &mut work), Ok((0, false)));
    assert_eq!(work, 1);
    assert_eq!(
        ordered_word_group(&mut groups, "c", &mut work),
        Err("rustc_contributor_work_limit")
    );
    assert_eq!(groups, [("a", 1), ("b", 0)]);
}
