use super::*;
use crate::AnalysisConfiguredTargetKey;
use crate::AnalysisTargetIdentity;
use crate::ConfiguredTargetValue;
use crate::DepsetOrder;
use crate::ProviderCollection;
use crate::ProviderValue;
use crate::analysis_value::publication_eq_owner_dependency_inputs;

struct Inputs {
    providers: OwnerDependencyProviderWitnesses,
    executable: FilesToRunProvider,
    native: AnalysisValue,
}

impl Inputs {
    fn new(split_executable: bool, split_native: bool) -> Self {
        let label = CanonicalLabel::parse("@@//:source").unwrap();
        let source = || DefaultInfo::from_source_file_target(label.clone(), None);
        let info = source();
        let executable = if split_executable {
            source().into_files_to_run()
        } else {
            info.files_to_run().clone()
        };
        let native = if split_native {
            source().files().clone()
        } else {
            info.files().clone()
        };
        Self {
            providers: OwnerDependencyProviderWitnesses::native(
                ProviderCollection::new(vec![ProviderValue::DefaultInfo(info)]).unwrap(),
            ),
            executable,
            native: AnalysisValue::tuple(vec![AnalysisValue::depset(native)]),
        }
    }

    fn row(
        &self,
    ) -> (
        &OwnerDependencyProviderWitnesses,
        Option<&FilesToRunProvider>,
    ) {
        (&self.providers, Some(&self.executable))
    }

    fn publication_eq(&self, other: &Self) -> bool {
        publication_eq_owner_dependency_inputs(
            std::iter::once((self.row(), other.row())),
            (&self.native, &other.native),
        )
    }

    fn witness(&self, budget: &mut WitnessBudget) -> Result<[u8; 32]> {
        let mut writer = WitnessWriter::new(budget, b"source-inputs-test-v1")?;
        write_source_dependency_values(&mut writer, std::iter::once(self.row()), &self.native)?;
        Ok(writer.finish())
    }
}

#[test]
fn exact_source_witness_preserves_executable_and_native_aliases() {
    let shared = Inputs::new(false, false);
    let equal = Inputs::new(false, false);
    let foreign_executable = Inputs::new(true, false);
    let foreign_native = Inputs::new(false, true);
    let witness = |inputs: &Inputs| {
        inputs
            .witness(&mut WitnessBudget::new(4096, 16 << 10))
            .unwrap()
    };
    assert!(shared.publication_eq(&equal));
    assert_eq!(witness(&shared), witness(&equal));
    for changed in [foreign_executable, foreign_native] {
        assert!(!shared.publication_eq(&changed));
        assert_ne!(witness(&shared), witness(&changed));
    }
}

#[test]
fn source_witness_distinguishes_depset_node_and_occurrence_partitions() {
    let shared = Inputs::new(false, false);
    let independent = Inputs::new(false, true);
    let mut split = Inputs::new(false, false);
    let files = split.executable.files();
    split.native = AnalysisValue::tuple(vec![AnalysisValue::depset(
        AnalysisDepset::new_with_occurrence(
            files.occurrence(),
            DepsetOrder::Default,
            vec![AnalysisValue::artifact(
                split.executable.executable().unwrap().clone(),
            )],
            Vec::new(),
        )
        .unwrap(),
    )]);
    let witness = |inputs: &Inputs| {
        inputs
            .witness(&mut WitnessBudget::new(4096, 16 << 10))
            .unwrap()
    };
    assert!(!shared.publication_eq(&split));
    assert!(!independent.publication_eq(&split));
    assert_ne!(witness(&shared), witness(&split));
    assert_ne!(witness(&independent), witness(&split));
}

#[test]
fn configured_target_witness_preserves_native_provider_aliases() {
    let source = CanonicalLabel::parse("@@//:source").unwrap();
    let default = || DefaultInfo::from_source_file_target(source.clone(), None);
    let providers = |default: DefaultInfo| {
        let groups = OutputGroupInfo::new([("files", default.files().clone())]).unwrap();
        ProviderCollection::new(vec![
            ProviderValue::DefaultInfo(default),
            ProviderValue::OutputGroupInfo(groups),
        ])
        .unwrap()
    };
    let admitted = providers(default());
    let dependency = OwnerDependencyProviderWitnesses::native(admitted.clone());
    let row = (&dependency, None);
    let target = |providers| {
        let key = AnalysisConfiguredTargetKey::new(
            CanonicalLabel::parse("@@//:libc").unwrap(),
            &b"configuration"[..],
        );
        AnalysisValue::tuple(vec![AnalysisValue::configured_target(
            ConfiguredTargetValue::new(AnalysisTargetIdentity::Rule(key), providers),
        )])
    };
    let shared = target(admitted);
    let independent = target(providers(default()));
    assert!(!publication_eq_owner_dependency_inputs(
        std::iter::once((row, row)),
        (&shared, &independent),
    ));
    let witness = |tuple: &AnalysisValue| {
        let mut budget = WitnessBudget::new(4096, 16 << 10);
        let mut writer = WitnessWriter::new(&mut budget, b"native-target-test-v1").unwrap();
        write_source_dependency_values(&mut writer, std::iter::once(row), tuple)?;
        Ok::<_, WitnessError>(writer.finish())
    };
    assert_ne!(witness(&shared).unwrap(), witness(&independent).unwrap());

    let unsupported = ProviderCollection::new(vec![
        ProviderValue::DefaultInfo(default()),
        ProviderValue::Occurrence(crate::ProviderOccurrence::new(
            ProviderIdentity::builtin("UnprovedInfo"),
            Vec::<(&str, AnalysisValue)>::new(),
        )),
    ])
    .unwrap();
    assert_eq!(
        witness(&target(unsupported)),
        Err(WitnessError::Unsupported)
    );
}

#[test]
fn file_dag_witness_preserves_derived_owner_and_ordered_aliases() {
    use std::sync::Arc;

    use slug_configuration_v2::SlugConfiguration;
    use slug_configuration_v2::native::host::AutoCpuToken;
    use slug_configuration_v2::native::host::HostConversionInputs;
    use slug_configuration_v2::native::host::HostPathFlavor;

    let host = HostConversionInputs::new(
        Some(AutoCpuToken::K8),
        Some(HostPathFlavor::Unix),
        None,
        Arc::from([]),
        Arc::from([]),
    )
    .unwrap();
    let configuration = SlugConfiguration::default_target(&host).unwrap();
    let root = crate::DerivedArtifactRoot::bin(configuration.clone()).unwrap();
    let owner = AnalysisConfiguredTargetKey::new(
        CanonicalLabel::parse("@@//:builder").unwrap(),
        configuration.shared_canonical_bytes(),
    );
    let platform = Arc::new(CanonicalLabel::parse("@@//:executor").unwrap());
    let value = |owner: AnalysisConfiguredTargetKey, shared| {
        let output = crate::ActionOutput::new(root.clone(), "out", ActionOutputKind::File);
        let build_child = || {
            AnalysisDepset::new(
                DepsetOrder::Default,
                vec![
                    AnalysisValue::artifact(AnalysisArtifact::Derived {
                        owner: owner.clone(),
                        output: output.clone(),
                    }),
                    AnalysisValue::artifact(AnalysisArtifact::Source(
                        CanonicalLabel::parse("@@//:child").unwrap(),
                    )),
                ],
                Vec::new(),
            )
            .unwrap()
        };
        let child = build_child();
        let parent = AnalysisDepset::new(
            DepsetOrder::Default,
            vec![AnalysisValue::artifact(AnalysisArtifact::Source(
                CanonicalLabel::parse("@@//:source").unwrap(),
            ))],
            vec![child.clone()],
        )
        .unwrap();
        let sibling = if shared { child } else { build_child() };
        AnalysisValue::tuple(vec![
            AnalysisValue::depset(parent),
            AnalysisValue::depset(sibling),
        ])
    };
    let witness = |tuple: &AnalysisValue| {
        let mut budget = WitnessBudget::new(4096, 1 << 20);
        let mut writer = WitnessWriter::new(&mut budget, b"native-file-dag-test-v1").unwrap();
        write_source_dependency_values(&mut writer, std::iter::empty(), tuple).unwrap();
        writer.finish()
    };
    let shared = value(owner.clone(), true);
    let exact = value(owner.clone(), true);
    assert!(shared.publication_eq(&exact));
    assert_eq!(witness(&shared), witness(&exact));
    for changed in [
        value(owner.clone(), false),
        value(owner.with_toolchain_execution_platform(platform), true),
    ] {
        assert!(!shared.publication_eq(&changed));
        assert_ne!(witness(&shared), witness(&changed));
    }
}

#[test]
fn source_witness_accounts_for_frames_and_alias_scratch() {
    let inputs = Inputs::new(false, false);
    let mut ample = WitnessBudget::new(4096, 16 << 10);
    let digest = inputs.witness(&mut ample).unwrap();
    let (work, bytes) = ample.remaining();
    let (work, bytes) = (4096 - work, (16 << 10) - bytes);
    let mut exact = WitnessBudget::new(work, bytes);
    assert_eq!(inputs.witness(&mut exact), Ok(digest));
    assert_eq!(exact.remaining(), (0, 0));
    for (work, bytes) in [(work - 1, bytes), (work, bytes - 1)] {
        assert_eq!(
            inputs.witness(&mut WitnessBudget::new(work, bytes)),
            Err(WitnessError::Limit),
        );
    }
}

#[test]
fn compact_native_configuration_commits_exact_bytes_across_backing_routes() {
    use slug_configuration_v2::native::host::AutoCpuToken;
    use slug_configuration_v2::native::host::HostConversionInputs;
    use slug_configuration_v2::native::host::HostPathFlavor;

    let host = HostConversionInputs::new(
        Some(AutoCpuToken::K8),
        Some(HostPathFlavor::Unix),
        None,
        Arc::from([]),
        Arc::from([]),
    )
    .unwrap();
    let native = SlugConfiguration::default_target(&host).unwrap();
    let root = crate::DerivedArtifactRoot::bin(native.clone()).unwrap();
    let output = crate::ActionOutput::new(root, "out", ActionOutputKind::File);
    let label = CanonicalLabel::parse("@@//:builder").unwrap();
    let shared = native.shared_canonical_bytes();
    let copied: Arc<[u8]> = Arc::from(&*shared);
    let second_copy: Arc<[u8]> = Arc::from(&*shared);
    let mut changed = shared.to_vec();
    changed[0] ^= 1;
    let changed: Arc<[u8]> = changed.into();

    let prove = |backings: [&Arc<[u8]>; 2], offered: (usize, usize), compact| {
        let mut budget = WitnessBudget::new(offered.0, offered.1);
        let domain = b"native-configuration-test-v1";
        let mut writer = if compact {
            WitnessWriter::new_with_native_configuration_commitments(&mut budget, domain)?
        } else {
            WitnessWriter::new(&mut budget, domain)?
        };
        let mut values = SourceValues {
            writer: &mut writer,
            aliases: SmallMap::new(),
            configuration_hashes: SmallMap::new(),
        };
        for backing in backings {
            values.artifact(&AnalysisArtifact::Derived {
                owner: AnalysisConfiguredTargetKey::new(label.clone(), Arc::clone(backing)),
                output: output.clone(),
            })?;
        }
        drop(values);
        let digest = writer.finish();
        let (work, bytes) = budget.remaining();
        Ok::<_, WitnessError>((digest, (offered.0 - work, offered.1 - bytes)))
    };

    let ample = (4096, 1 << 20);
    let (digest, native_cost) = prove([&shared, &shared], ample, true).unwrap();
    let (same, copied_cost) = prove([&copied, &copied], ample, true).unwrap();
    let (equal, two_backings_cost) = prove([&copied, &second_copy], ample, true).unwrap();
    assert!(!Arc::ptr_eq(&shared, &copied));
    assert!(!Arc::ptr_eq(&copied, &second_copy));
    assert_eq!(digest, same);
    assert_eq!(digest, equal);
    assert!(copied_cost.0 - native_cost.0 >= shared.len().div_ceil(256));
    assert!(two_backings_cost.0 - copied_cost.0 >= shared.len().div_ceil(256));
    assert_ne!(prove([&shared, &changed], ample, true).unwrap().0, digest);
    let (ordinary, ordinary_cost) = prove([&shared, &shared], ample, false).unwrap();
    assert_eq!(
        prove([&copied, &second_copy], ample, false),
        Ok((ordinary, ordinary_cost))
    );
    assert_eq!(ordinary_cost.1 - native_cost.1, 4 * (shared.len() - 40));

    let (work, bytes) = copied_cost;
    assert_eq!(
        prove([&copied, &copied], (work, bytes), true),
        Ok((digest, copied_cost))
    );
    for budget in [(work - 1, bytes), (work, bytes - 1)] {
        assert_eq!(
            prove([&copied, &copied], budget, true),
            Err(WitnessError::Limit)
        );
    }
}

#[test]
fn nested_owner_scratch_is_temporary_but_work_and_bytes_are_sticky() {
    let mut budget = WitnessBudget::new(8, 100);
    budget.limit_scratch(20);
    let result = budget.with_scratch_limit(6, |budget, effective| {
        assert_eq!(effective, 6);
        budget.charge_scratch(1, 6)?;
        budget.charge_scratch(1, 1)?;
        Ok([0; 32])
    });
    assert_eq!(result, Err(WitnessError::Limit));
    assert_eq!(budget.remaining(), (7, 94));
    assert_eq!(budget.scratch, Some(20));
    assert_eq!(budget.with_scratch_limit(30, |budget, effective| {
        assert_eq!(effective, 20);
        budget.charge_scratch(1, 20)?;
        Ok([7; 32])
    }), Ok([7; 32]));
    assert_eq!(budget.remaining(), (6, 74));
    assert_eq!(budget.scratch, Some(20));

    // The owner reserves its co-live controls from the effective cap, not
    // from the larger nominal resolver headroom. One byte short must refuse.
    let prove = |budget: &mut WitnessBudget| {
        budget.with_scratch_limit(30, |budget, effective| {
            let payload = effective.checked_sub(6).ok_or(WitnessError::Limit)?;
            budget.charge(1, 6)?;
            budget.limit_scratch(payload);
            budget.charge_scratch(1, 14)?;
            Ok([9; 32])
        })
    };
    for cap in [19, 20] {
        let mut nested = WitnessBudget::new(8, 100);
        nested.limit_scratch(cap);
        if cap == 19 {
            assert_eq!(prove(&mut nested), Err(WitnessError::Limit));
            assert_eq!(nested.remaining(), (7, 94));
        } else {
            assert_eq!(prove(&mut nested), Ok([9; 32]));
            assert_eq!(nested.remaining(), (6, 80));
        }
        assert_eq!(nested.scratch, Some(cap));
    }
}
