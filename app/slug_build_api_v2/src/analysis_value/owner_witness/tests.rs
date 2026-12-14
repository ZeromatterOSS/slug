use super::*;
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
