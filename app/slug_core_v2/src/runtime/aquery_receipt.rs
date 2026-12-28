//! Exact configured declarations and ordered artifact identities for Aquery deps.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::fmt::Write as _;
use std::sync::Arc;

use compact_str::CompactString;
use sha2::Digest;
use sha2::Sha256;
use slug_analysis_v2::ConfiguredAction;
use slug_analysis_v2::ConfiguredCppCompileActionView;
use slug_build_api_v2::ActionKind;
use slug_build_api_v2::ActionOutput;
use slug_build_api_v2::ActionOutputKind;
use slug_build_api_v2::ActionOutputMetadata;
use slug_build_api_v2::AnalysisArtifact;
use slug_build_api_v2::AnalysisConfiguredTargetKey;
use slug_build_api_v2::AnalysisValueKind;
use slug_build_api_v2::CallableNode;
use slug_build_api_v2::CppCompileConstruction;
use slug_build_api_v2::CppCompileData;
use slug_build_api_v2::RetainedArgCall;
use slug_build_api_v2::RetainedArgsInputs;
use slug_build_api_v2::RetainedCommandLineSegment;
use slug_build_api_v2::RetainedCppFragment;
use slug_build_api_v2::RetainedVectorSource;
use slug_build_api_v2::RunfilesSupport;
use slug_build_api_v2::RunfilesSupportActionSpec;
use slug_build_api_v2::SpawnSpec;
use slug_build_api_v2::SymlinkTarget;
use slug_build_api_v2::WorkspaceStatusArtifactKind;
use slug_build_api_v2::actions::ForcedMultilineParamCommitment;
use slug_build_api_v2::actions::ObservedSpawnArguments;
use slug_build_api_v2::actions::runfiles_support::RunfilesSupportInputRole;
use slug_build_api_v2::analysis_value::owner_witness::WitnessBudget;
use slug_build_api_v2::analysis_value::owner_witness::WitnessError;
use slug_build_api_v2::analysis_value::owner_witness::WitnessWriter;
use slug_build_api_v2::analysis_value::owner_witness::write_closed_sequence_mapper;
use slug_identity_v2::CanonicalLabel;
use slug_query_v2::receipt::GRAPH_RECEIPT_VERSION;
use slug_query_v2::receipt::GraphReceiptDigest;
use slug_query_v2::receipt::GraphReceiptError;
use slug_query_v2::receipt::GraphReceiptLimit;
use slug_query_v2::receipt::GraphReceiptLimits;
use slug_query_v2::receipt::GraphReceiptRecord;
use slug_query_v2::receipt::GraphReceiptValue;
use slug_query_v2::receipt::GraphReceiptVerb;
use slug_query_v2::receipt::GraphReceiptWriter;
use slug_query_v2::receipt::WrittenGraphValue;
use slug_workspace_v2::NormalizedAbsolutePath;
use starlark_map::Hashed;
use starlark_map::small_map::SmallMap;

use super::BuildCommandEvaluation;
use super::aquery_file_action_fields::FileActionFields;
use super::aquery_file_action_fields::FileActionOmission;
use super::aquery_file_action_fields::ManifestLayoutReceipt;
use super::aquery_file_action_fields::write_file_action_fields;
use super::aquery_spawn_fields::pairs;
use super::aquery_spawn_fields::texts;
use super::aquery_spawn_fields::write_spawn_fields;
use super::aquery_text::text_mnemonic;
use super::configured_receipt::CONFIGURATION_BYTES;
use super::configured_receipt::ReceiptConfigurations;
use super::configured_receipt::label_components;
use super::configured_receipt::write_artifact_owner;
use super::configured_receipt::write_label;
use super::spawn_query_inputs::DeclaredInput;
use super::spawn_query_inputs::DeclaredInputSource;
use super::spawn_query_inputs::DeclaredSpawnRole;
use super::spawn_query_inputs::visit_declared_artifact_sources;
use super::spawn_query_inputs::visit_declared_spawn_inputs;
use super::symlink_action_equivalence::admitted_artifact_symlink;
use super::symlink_action_equivalence::equivalent_artifact_symlinks;

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[path = "aquery_rust_owner.rs"]
mod rust_owner;

#[path = "aquery_authored_args.rs"]
mod authored_args;
#[path = "aquery_cache_rustc.rs"]
mod cache_rustc;
pub(super) use cache_rustc::selected as selected_cache_rustc;
#[path = "aquery_cargo_manifest_inputs.rs"]
mod cargo_manifest_inputs;
#[cfg(all(
    test,
    feature = "installed-cquery-diagnostic",
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
pub(in crate::runtime) fn check_cargo_provider_file_join(
    evaluation: &BuildCommandEvaluation,
    action: &ConfiguredAction,
    ordinal: u32,
) -> Result<[usize; 4], &'static str> {
    let (producers, _, _) =
        declaration_producers(evaluation).map_err(|_| "cargo_producer_table")?;
    let coordinate =
        |artifact: &AnalysisArtifact| declared_artifact_coordinate(&producers, artifact);
    cargo_manifest_inputs::installed::check_provider_file_join(action, ordinal, &coordinate)
}

#[cfg(all(
    test,
    feature = "installed-cquery-diagnostic",
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
pub(in crate::runtime) fn check_cargo_callback_for_test(
    evaluation: &BuildCommandEvaluation,
    action: &ConfiguredAction,
    ordinal: u32,
) -> Result<([usize; 4], cargo_manifest_inputs::installed::CallbackCheck), &'static str> {
    let (producers, _, _) =
        declaration_producers(evaluation).map_err(|_| "cargo_producer_table")?;
    let coordinate =
        |artifact: &AnalysisArtifact| declared_artifact_coordinate(&producers, artifact);
    let operand =
        cargo_manifest_inputs::installed::check_provider_file_join(action, ordinal, &coordinate)?;
    let callback = cargo_manifest_inputs::installed::check_callback(action, ordinal, &producers)?;
    Ok((operand, callback))
}

#[path = "aquery_cpp_features.rs"]
mod cpp_features;
#[path = "aquery_cpp_values.rs"]
mod cpp_values;
#[cfg(test)]
pub(super) use cpp_values::check_cpp_pic_callback_for_test;
#[cfg(test)]
pub(super) use cpp_values::owner_contexts_for_test;
#[path = "aquery_plain_file_owner.rs"]
mod plain_file_owner;
#[path = "aquery_prerequisite_membership.rs"]
mod prerequisite_membership;
#[path = "aquery_requested_roots.rs"]
mod requested_roots;
#[cfg(test)]
pub(super) use requested_roots::publication_coordinate as requested_publication_coordinate_for_test;
#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[path = "aquery_rustc_contributors.rs"]
mod rustc_contributors;
#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[path = "aquery_rustc_wrapper_observation.rs"]
pub(in crate::runtime) mod rustc_wrapper;
#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[path = "aquery_rustc_extern.rs"]
mod rustc_extern;
#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[path = "aquery_rustc_sysroot.rs"]
mod rustc_sysroot;
#[path = "aquery_rust_dirname_owner.rs"]
mod rust_dirname_owner;
#[cfg(all(
    test,
    feature = "installed-cquery-diagnostic",
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
pub(in crate::runtime) use rust_dirname_owner::pinned_stdlib_declared_input;
#[cfg(all(
    test,
    feature = "installed-cquery-diagnostic",
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
pub(in crate::runtime) use rust_dirname_owner::same_pinned_stdlib_file_slots;
pub(super) use rust_dirname_owner::selected_bootstrap_rustc;
#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
pub(in crate::runtime) use rust_dirname_owner::selected_rust_toolchain;
#[path = "aquery_runfiles_dag.rs"]
mod runfiles_dag;
#[path = "aquery_rustc_mapper.rs"]
mod rustc_mapper;
#[cfg(all(
    test,
    feature = "installed-cquery-diagnostic",
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
pub(in crate::runtime) use rustc_mapper::bind_crate_dirname;
#[cfg(all(
    test,
    feature = "installed-cquery-diagnostic",
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
pub(in crate::runtime) use rustc_mapper::PinnedFileMapper;
#[cfg(all(
    test,
    feature = "installed-cquery-diagnostic",
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
pub(in crate::runtime) use rustc_mapper::pinned_crate_dirname_mapper;
#[cfg(all(
    test,
    feature = "installed-cquery-diagnostic",
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
pub(in crate::runtime) use rustc_mapper::pinned_file_mapper;
#[path = "aquery_spawn_resource_witness.rs"]
mod resource_witness;

const MAX_ACTIONS: usize = 8_192;
const MAX_OUTPUTS: usize = 32_768;
pub(super) const MAX_VISITS: usize = 2_000_000;
// The declaration and primary rendered-field limits remain unchanged. Only
// the post-required authored/owner traversal shares this larger allowance.
pub(in crate::runtime) const TERMINAL_VISITS: usize = 8_000_000;
pub(super) const MAX_BYTES: usize = 64 << 20;
// Keep the original logical row ceiling when a member no longer owns a
// separate wire row. Every member still pays one typed scalar visit.
const MIN_DECLARATION_ROW_VISITS: usize = 3;
const MAX_DECLARATION_ROWS: usize = MAX_VISITS / MIN_DECLARATION_ROW_VISITS;
const MAX_PATH_BYTES: usize = 4_096;
const MAX_DECLARATION_BYTES: usize = MAX_BYTES - CONFIGURATION_BYTES;
type Producers<'a> = HashMap<(AnalysisConfiguredTargetKey, &'a ActionOutput), Producer<'a>>;
type CppFragments<'a> = SmallMap<&'a RetainedCppFragment, ()>;

struct Producer<'a> {
    declaration: &'a ConfiguredAction,
    ordinal: u32,
    slot: u32,
}

fn register_producer<'a>(
    producers: &mut Producers<'a>,
    owner: &AnalysisConfiguredTargetKey,
    output: &'a ActionOutput,
    producer: Producer<'a>,
) -> Result<(), GraphReceiptError> {
    match producers.entry((owner.clone(), output)) {
        Entry::Vacant(entry) => {
            entry.insert(producer);
        }
        Entry::Occupied(entry) => {
            // Preserve the first exact declared owner/output coordinate.
            // Cross-owner execution coalescing has no role in this receipt.
            let first = entry.get().declaration;
            if first.context().owner() != producer.declaration.context().owner()
                || equivalent_artifact_symlinks(first, producer.declaration) != Some(true)
            {
                return Err(GraphReceiptError::Unsupported(
                    "duplicate output without exact symlink equivalence",
                ));
            }
        }
    }
    Ok(())
}

pub(super) struct AqueryDeclarationReceipt<'a> {
    producers: Arc<Producers<'a>>,
    configurations: GraphReceiptDigest,
    declarations: GraphReceiptDigest,
    action_count: usize,
    input_roles_unprojected: usize,
    prerequisites: Option<Result<PrerequisiteCapture<'a>, GraphReceiptError>>,
}

#[cfg(test)]
pub(super) fn prerequisite_commitment_for_test(
    members: &mut [[u8; 32]],
) -> Result<(usize, [u8; 32]), GraphReceiptError> {
    let commitment =
        prerequisite_membership::Commitment::from_fingerprints(members, &mut (200_000, 64 << 20))?;
    Ok((commitment.count, commitment.digest))
}

// Visits and bytes left entering walk, fingerprint and sort, then at return.
type PrerequisiteBalances = [Option<[usize; 2]>; 4];

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
type PrerequisiteFamilyRefusal = (usize, &'static str, usize, [usize; 4]);

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[derive(Default)]
struct PrerequisiteFamilyWork {
    refusal: Option<PrerequisiteFamilyRefusal>,
    coupled_hits: u32,
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
fn prerequisite_family_refusal(
    ordinal: usize,
    available: usize,
    action: &ConfiguredAction,
) -> Option<PrerequisiteFamilyRefusal> {
    let path_len = |artifact: Option<&AnalysisArtifact>| match artifact {
        Some(AnalysisArtifact::Derived { output, .. }) => output.path().len(),
        _ => 0,
    };
    let (family, lengths) = if let Some(spec) = action.runfiles_support_spec() {
        let family = match spec {
            RunfilesSupportActionSpec::SymlinkTree { .. } => "symlink_tree",
            RunfilesSupportActionSpec::RunfilesTree { .. } => "runfiles_tree",
            RunfilesSupportActionSpec::SourceSymlinkManifest { .. } => "source_symlink_manifest",
            RunfilesSupportActionSpec::RepoMappingManifest { .. } => "repo_mapping_manifest",
        };
        let support = spec.support();
        (
            family,
            [
                path_len(Some(&support.input_manifest)),
                path_len(Some(&support.tree)),
                path_len(support.manifest.as_ref()),
                path_len(support.repo_mapping_manifest.as_ref()),
            ],
        )
    } else {
        let spec = action.symlink_spec()?;
        let target = match spec.target() {
            SymlinkTarget::Artifact { input, .. } => path_len(Some(input)),
            SymlinkTarget::AbsolutePath { .. } => 0,
        };
        (
            "artifact_symlink",
            [spec.output().path().len(), target, 0, 0],
        )
    };
    Some((ordinal, family, available, lengths))
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[derive(Default)]
struct PrerequisiteProviderWork {
    spent: [[usize; 2]; 3],
    refusal: Option<(usize, usize, usize, usize)>,
    // Completed membership tests [exact direct singleton, full traversal].
    membership: [u32; 2],
}

struct PrerequisiteCapture<'a> {
    evaluation: &'a BuildCommandEvaluation,
    graph: prerequisite_membership::PrerequisiteGraph,
    allowance: (usize, usize),
}

impl<'a> PrerequisiteCapture<'a> {
    // This temporary capture is bounded by the declaration shape. The normal
    // declaration writer has independent failure custody.
    const BUDGET: (usize, usize) = (MAX_VISITS, MAX_DECLARATION_BYTES);

    fn new(
        evaluation: &'a BuildCommandEvaluation,
        actions: usize,
        edge_limit: usize,
    ) -> Result<Self, GraphReceiptError> {
        let mut allowance = Self::BUDGET;
        let graph =
            prerequisite_membership::PrerequisiteGraph::new(actions, edge_limit, &mut allowance)?;
        Ok(Self {
            evaluation,
            graph,
            allowance,
        })
    }

    fn settlement_cost(&self, seeds: &PendingActions) -> (usize, usize) {
        (
            Self::BUDGET.0 - self.allowance.0 + seeds.0.len(),
            Self::BUDGET.1 - self.allowance.1 + std::mem::size_of::<PendingActions>(),
        )
    }

    fn close(
        &self,
        evaluation: &BuildCommandEvaluation,
        producers: &Producers<'_>,
        seeds: PendingActions,
        budget: &mut (usize, usize),
        cache_ordinal: Option<u32>,
        balances: &mut PrerequisiteBalances,
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        family_work: &mut PrerequisiteFamilyWork,
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))] walk_work: &mut Option<
            [usize; 2],
        >,
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        provider_work: &mut PrerequisiteProviderWork,
    ) -> Result<
        (prerequisite_membership::Commitment, Option<cache_rustc::Binding<'a>>),
        (&'static str, GraphReceiptError),
    > {
        use prerequisite_membership::Commitment;
        use prerequisite_membership::charge;
        const SCOPE: GraphReceiptError =
            GraphReceiptError::Unsupported("prerequisite fingerprint owner");

        if !std::ptr::eq(self.evaluation, evaluation) {
            return Err(("settlement", SCOPE));
        }
        let (visits, bytes) = self.settlement_cost(&seeds);
        charge(budget, visits, bytes).map_err(|error| ("settlement", error))?;
        balances[0] = Some([budget.0, budget.1]);
        let (membership, mut structural) = self
            .graph
            .select_receipt(
                &seeds,
                budget,
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                walk_work,
            )
            .map_err(|error| ("walk", error))?;
        balances[1] = Some([budget.0, budget.1]);
        let selected_evaluation: &'a BuildCommandEvaluation = self.evaluation;
        let mut owners = selected_evaluation.analyses();
        let mut owner = owners.next().ok_or(("fingerprint", SCOPE))?;
        let mut start = 0;
        let mut end = owner.actions().len();
        let mut phase = "fingerprint";
        // The selected coupled actions can be adjacent. Retain one borrowed
        // peer from the exact immutable producer table used below.
        let mut coupled_peer = None;
        let mut cache_binding = None;
        let fingerprint =
            |global: usize,
             budget: &mut (usize, usize),
             structural: &mut prerequisite_membership::StructuralVisits| {
                while global >= end {
                    structural.visit_declarations(budget, 1)?;
                    owner = owners.next().ok_or(SCOPE)?;
                    start = end;
                    end += owner.actions().len();
                }
                let ordinal = global.checked_sub(start).ok_or(SCOPE)?;
                let actions = owner.actions();
                let action = actions.get(ordinal).ok_or(SCOPE)?;
                let owner = owner.configured_target_key().ok_or(SCOPE)?;
                // Cover the action dispatch and the cold or reused family's
                // independent declared-output check.
                structural.visit_declarations(budget, 1 + action.outputs().len())?;
                let _reused_peer = validate_prerequisite_execution_family(
                    action,
                    producers,
                    &mut coupled_peer,
                    Some((actions, ordinal)),
                    budget,
                )
                .inspect_err(|_| {
                    phase = "family";
                    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                    {
                        family_work.refusal = prerequisite_family_refusal(global, budget.0, action);
                    }
                })?;
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                {
                    family_work.coupled_hits += u32::from(_reused_peer);
                }
                if let Some(spawn) = action.spawn_spec() {
                    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                    let PrerequisiteProviderWork {
                        spent,
                        refusal,
                        membership,
                    } = &mut *provider_work;
                    super::action_prerequisites::runfiles::validate_providers_charged(
                        spawn,
                        |artifact| {
                            let missing =
                                GraphReceiptError::Unsupported("FilesToRun prerequisite producer");
                            let AnalysisArtifact::Derived { owner, output } = artifact else {
                                return Err(missing);
                            };
                            producers
                                .get(&(owner.clone(), output))
                                .map(|producer| producer.declaration)
                                .ok_or(missing)
                        },
                        |_debit, work, bytes| {
                            let result = charge(budget, work, bytes);
                            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                            if result.is_ok() {
                                let paid = &mut spent[_debit as usize];
                                paid[0] += work;
                                paid[1] += bytes;
                            } else {
                                *refusal = Some((global, _debit as usize, work, bytes));
                            }
                            result
                        },
                        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                        membership,
                    )
                    .inspect_err(|_| phase = "provider")?;
                }
                let (fingerprint, bytes) =
                    crate::runtime::PlannedAction::bootstrap_producer_digest(
                        owner, ordinal, action, budget.1,
                    )
                    .map_err(|error| match error {
                        "bootstrap producer encoding exceeds 512 KiB" => {
                            GraphReceiptError::Limit(GraphReceiptLimit::Bytes)
                        }
                        _ => SCOPE,
                    })?;
                charge(budget, 0, bytes)?;
                if cache_ordinal.is_some_and(|selected| selected as usize == global) {
                    cache_binding = cache_rustc::Binding::new(action, owner, global, ordinal, fingerprint);
                }
                Ok(fingerprint)
            };
        let mut members =
            Commitment::fingerprint_membership(membership, budget, &mut structural, fingerprint)
                .map_err(|error| (phase, error))?;
        balances[2] = Some([budget.0, budget.1]);
        let result = structural
            .finish_commitment(&mut members, budget)
            .map_err(|error| ("sort", error))?;
        charge(budget, 1, 256).map_err(|error| ("envelope", error))?;
        Ok((result, cache_binding))
    }
}

impl<'a> AqueryDeclarationReceipt<'a> {
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(super) fn identity(&self) -> (&[u8; 32], usize) {
        (&self.declarations.sha256, self.action_count)
    }

    #[cfg(test)]
    pub(super) fn requested_roots_for_test(
        &self,
        evaluation: &BuildCommandEvaluation,
        budget: &mut (usize, usize),
    ) -> Result<Vec<[u8; 32]>, GraphReceiptError> {
        requested_roots::capture(evaluation, &self.producers, budget)
            .map(|receipt| receipt.commitments().to_vec())
    }

    #[cfg(test)]
    pub(super) fn requested_prerequisites_for_test(
        &self,
        evaluation: &BuildCommandEvaluation,
        budget: &mut (usize, usize),
    ) -> Result<(usize, [u8; 32]), GraphReceiptError> {
        let capture = self
            .prerequisites
            .as_ref()
            .expect("fixture opted into prerequisite capture")
            .as_ref()
            .map_err(|error| *error)?;
        let mut seeds = PendingActions::default();
        requested_roots::capture_with_seeds(evaluation, &self.producers, budget, |seed| {
            if let requested_roots::OrdinarySeed::Producer(ordinal) = seed {
                seeds.insert(ordinal);
            }
        })?;
        let (commitment, _) = capture
            .close(
                evaluation,
                &self.producers,
                seeds,
                budget,
                None,
                &mut [None; 4],
                #[cfg(feature = "installed-cquery-diagnostic")]
                &mut PrerequisiteFamilyWork::default(),
                #[cfg(feature = "installed-cquery-diagnostic")]
                &mut None,
                #[cfg(feature = "installed-cquery-diagnostic")]
                &mut PrerequisiteProviderWork::default(),
            )
            .map_err(|(_, error)| error)?;
        Ok((commitment.count, commitment.digest))
    }

    #[cfg(test)]
    pub(super) fn check_prerequisite_family_peer_for_test(
        &self,
        first: &ConfiguredAction,
        second: &ConfiguredAction,
    ) {
        let mut peer = None;
        let mut check = |action: &ConfiguredAction, visits| {
            // Match the production entry's independent action/output charge.
            let mut budget = (visits, 0);
            prerequisite_membership::charge(&mut budget, 1 + action.outputs().len(), 0)?;
            validate_prerequisite_execution_family(
                action,
                &self.producers,
                &mut peer,
                None,
                &mut budget,
            )
            .map(|reused| (reused, budget))
        };
        let work = Err(GraphReceiptError::Limit(GraphReceiptLimit::Visits));
        assert!(matches!(check(first, 20_000), Ok((false, _))));
        let equal = second.clone();
        assert_eq!(&equal, second);
        assert_eq!(check(&equal, 3), work);
        assert_eq!(check(second, 2), work);
        assert_eq!(check(second, 3), Ok((true, (0, 0))));
        assert_eq!(check(second, 3), work);
    }

    #[cfg(test)]
    pub(super) fn check_refused_prerequisite_capture_for_test(
        &self,
        evaluation: &BuildCommandEvaluation,
    ) {
        let refused = declarations_inner(
            evaluation,
            Some(0),
            #[cfg(feature = "installed-cquery-diagnostic")]
            None,
        )
        .unwrap();
        assert_eq!(refused.configurations, self.configurations);
        assert_eq!(refused.declarations, self.declarations);
        assert_eq!(refused.action_count, self.action_count);
        assert!(matches!(
            refused.prerequisites,
            Some(Err(GraphReceiptError::Limit(GraphReceiptLimit::Rows))),
        ));
    }

    pub(super) fn action_fields(&self) -> ActionFields<'a> {
        let writer = GraphReceiptWriter::new(
            GraphReceiptVerb::Aquery,
            FIELD_SECTION,
            GraphReceiptLimits::new(
                MAX_ACTIONS,
                MAX_VISITS.saturating_sub(self.configurations.visits + self.declarations.visits),
                (64usize << 20).saturating_sub(
                    self.configurations.encoded_bytes + self.declarations.encoded_bytes,
                ),
                16,
            ),
        );
        let mut coverage = FieldCoverage::default();
        if let Err(error) = &writer {
            coverage
                .samples
                .note(Omission::FieldRefusal, None, refusal_reason(*error));
        }
        ActionFields {
            producers: self.producers.clone(),
            writer: writer.ok(),
            ordinal: 0,
            coverage,
            rustc_parameter: RustcParameterProjection::default(),
            cache_rustc: cache_rustc::Projection::default(),
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            rustc_call_range: None,
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            rustc_wrapper: None,
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            family_command: None,
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            family_declarations: self.declarations.sha256,
            manifest_layout: ManifestLayoutReceipt::default(),
            cpp_values: None,
        }
    }

    fn try_rust_file_mapper_owner(
        &self,
        authored: &mut GraphReceiptWriter,
        remaining: &mut (usize, usize),
        ordinal: u32,
        action: &ConfiguredAction,
    ) -> Result<(bool, Option<[u32; 2]>), GraphReceiptError> {
        let Some(primary) = action.outputs().first() else {
            return Ok((false, None));
        };
        if remaining.0 == 0 || remaining.1 == 0 {
            return Ok((false, None));
        }
        let owner = action.context().owner().artifact_owner();
        if !self
            .producers
            .get(&(owner.clone(), primary))
            .is_some_and(|producer| {
                producer.ordinal == ordinal && std::ptr::eq(producer.declaration, action)
            })
        {
            return Ok((false, None));
        }
        let Ok(view) = slug_analysis_v2::ConfiguredSpawnActionView::from_configured_action(action)
        else {
            return Ok((false, None));
        };
        let Ok(frame) = rust_dirname_owner::admit(&view, &owner, &mut remaining.0) else {
            return Ok((false, None));
        };
        let coordinate =
            |artifact: &AnalysisArtifact| declared_artifact_coordinate(&self.producers, artifact);
        let mut out_dir_work = 0;
        let mut out_dir = None;
        let written = authored
            .try_supplement_within(rust_dirname_owner::SUPPLEMENT, remaining, |row| {
                out_dir = frame.write(row, ordinal, &coordinate, &mut out_dir_work)?;
                Ok(())
            })?
            .is_ok();
        // The final field checked this work against the actual trial residual
        // in addition to its own wire visits and bytes.
        remaining.0 -= out_dir_work;
        Ok((written, out_dir.filter(|_| written)))
    }

    fn try_configured_sequence_mapper(
        &self,
        authored: &mut GraphReceiptWriter,
        remaining: &mut (usize, usize),
        ordinal: u32,
        action: &ConfiguredAction,
    ) -> Result<Result<(), GraphReceiptError>, GraphReceiptError> {
        const SCOPE: GraphReceiptError =
            GraphReceiptError::Unsupported("configured mapped Args operand");
        let evidence = (|| {
            let owner = action.context().owner().artifact_owner();
            let output = action.outputs().first().ok_or(SCOPE)?;
            if !self
                .producers
                .get(&(owner, output))
                .is_some_and(|producer| {
                    producer.ordinal == ordinal && std::ptr::eq(producer.declaration, action)
                })
            {
                return Err(SCOPE);
            }
            let spawn = action.spawn_spec().ok_or(SCOPE)?;
            let mut budget = WitnessBudget::new(remaining.0, remaining.1);
            let result = (|| {
                let mut candidate = None;
                for (segment, part) in spawn.command_line().segments().iter().enumerate() {
                    budget.charge(1, 0)?;
                    let RetainedCommandLineSegment::ArgsSnapshot(args) = part else {
                        continue;
                    };
                    for (call, arg) in args.recipe().calls().iter().enumerate() {
                        budget.charge(1, 0)?;
                        let vector = match arg {
                            RetainedArgCall::AddAll(vector)
                            | RetainedArgCall::AddJoined(vector) => vector,
                            RetainedArgCall::Scalar(_) => continue,
                        };
                        let RetainedVectorSource::Mapped {
                            inputs,
                            mapper,
                            registration_location,
                        } = vector.source()
                        else {
                            continue;
                        };
                        let position = [segment as u32, call as u32];
                        if candidate
                            .replace((position, inputs, mapper, registration_location.as_deref()))
                            .is_some()
                        {
                            return Err(WitnessError::Unsupported);
                        }
                    }
                }
                let (position, inputs, mapper, registration) =
                    candidate.ok_or(WitnessError::Unsupported)?;
                let mut writer =
                    WitnessWriter::new(&mut budget, b"slug-configured-args-mapper-v1")?;
                write_closed_sequence_mapper(
                    &mut writer,
                    inputs,
                    mapper,
                    slug_analysis_v2::starlark_rule::configured_rule_owner_witness,
                    slug_loading_v2::function_owner::configured_callable_source_witness,
                )?;
                Ok((position, registration, writer.finish()))
            })();
            *remaining = budget.remaining();
            result.map_err(|error| match error {
                WitnessError::Limit => {
                    GraphReceiptError::Unsupported("configured_mapper_proof_limit")
                }
                WitnessError::Invalid => {
                    GraphReceiptError::Unsupported("configured_mapper_invalid_proof")
                }
                WitnessError::Unsupported => SCOPE,
            })
        })();
        let ([segment, call], registration, digest) = match evidence {
            Ok(evidence) => evidence,
            Err(error) => return Ok(Err(error)),
        };
        const CONFIGURED_MAPPER_SUPPLEMENT: u16 = 4;
        authored.try_supplement_within(CONFIGURED_MAPPER_SUPPLEMENT, remaining, |row| {
            row.field(1, |value| value.u32(ordinal))?;
            row.field(2, |value| value.u32(segment))?;
            row.field(3, |value| value.u32(call))?;
            row.field(4, |value| match registration {
                Some(location) => value.present(|value| value.text(location)),
                None => value.absent(),
            })?;
            row.field(5, |value| value.bytes(&digest))
        })
    }

    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(in crate::runtime) fn inspect_rust_owner(
        &self, owner: &slug_analysis_v2::ConfiguredNodeResult, first_ordinal: usize, rustc_ordinal: usize,
    ) -> serde_json::Value {
        rust_owner::inspect(owner, first_ordinal, rustc_ordinal, &self.declarations.sha256, &self.producers)
    }

    #[cfg(test)]
    pub(super) fn terminal_json(
        self,
        fields: ActionFields<'_>,
        evaluation: &BuildCommandEvaluation,
    ) -> Result<String, GraphReceiptError> {
        self.terminal_json_inner(
            fields,
            evaluation,
            #[cfg(feature = "installed-cquery-diagnostic")]
            None,
        )
    }

    pub(super) fn terminal_json_inner(
        mut self,
        fields: ActionFields<'_>,
        evaluation: &BuildCommandEvaluation,
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))] mut cargo_probe: Option<
            &mut CargoCallbackProbe,
        >,
    ) -> Result<String, GraphReceiptError> {
        if !Arc::ptr_eq(&self.producers, &fields.producers) {
            return Err(GraphReceiptError::Unsupported(
                "Aquery fields from a different declaration owner",
            ));
        }
        let mut prerequisite_capture = self.prerequisites.take();
        let mut output = self
            .configurations
            .terminal_json(GraphReceiptVerb::Aquery, "configurations")?;
        output.push_str(
            &self
                .declarations
                .terminal_json(GraphReceiptVerb::Aquery, "aquery_declarations")?,
        );

        let mut roots = Err(GraphReceiptError::Unsupported(
            "requested roots residual unavailable",
        ));
        let mut prerequisites = None;
        let mut fields = fields;
        let cache_rustc = if fields.ordinal as usize == self.action_count {
            std::mem::take(&mut fields.cache_rustc)
        } else {
            cache_rustc::Projection::Refused
        };
        let (fields, mut coverage, rustc_parameter) = fields.finish(self.action_count);
        let mut samples = std::mem::take(&mut coverage.samples);
        if let Some(fields) = fields {
            let (field_visits, field_bytes) = fields.finished_usage()?;
            // Preserve the accepted argv/environment digest if the supplementary
            // authored projection cannot fit the rest of this verb's allowance.
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            let visit_limit = cargo_probe.as_deref().map_or(TERMINAL_VISITS, CargoCallbackProbe::terminal_visit_limit);
            #[cfg(not(all(test, feature = "installed-cquery-diagnostic")))]
            let visit_limit = TERMINAL_VISITS;
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            if let Some(probe) = cargo_probe.as_deref_mut().and_then(|probe| probe.terminal_work.as_mut()) {
                probe.required = Some([
                    self.configurations,
                    self.declarations,
                    fields.current_digest()?,
                ]);
            }
            let visits = visit_limit.saturating_sub(
                self.configurations.visits + self.declarations.visits + field_visits,
            );
            let bytes = MAX_BYTES.saturating_sub(
                self.configurations.encoded_bytes + self.declarations.encoded_bytes + field_bytes,
            );
            let mut completed = 0;
            let mut first_partial = None;
            let mut file_owners = PendingActions::default();
            let mut cargo_operands = PendingActions::default();
            let first_pending = coverage.pending_authored.first();
            let mut selected_mapper_owner = None;
            let mut duplicate_mapper_owner = false;
            let file_blocker = authored_args::BlockedRecipe::FileDepset as usize;
            let mut rustc_mixed_file_shapes = [0; 5];
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            let mut first_mixed_recipe = None;
            let mapped_sequence = authored_args::BlockedRecipe::MappedSequence as usize;
            let mut blocked = [0; authored_args::BLOCKED_RECIPE_KEYS.len()];
            let mut blocker_groups = [0; authored_args::BLOCKER_GROUPS];
            let coordinate = |artifact: &AnalysisArtifact| {
                declared_artifact_coordinate(&self.producers, artifact)
            };
            let authored = authored_args::capture(
                evaluation,
                visits,
                bytes,
                &coordinate,
                |ordinal, action, omission| {
                    if rust_dirname_owner::selected_bootstrap_rustc(
                        action.context().owner(),
                        action.spawn_spec().expect("authored Spawn"),
                    ) {
                        duplicate_mapper_owner |=
                            selected_mapper_owner.replace((ordinal, action)).is_some();
                    }
                    if coverage.pending_authored.contains(ordinal) {
                        let blocker = omission.blocked();
                        if !blocker.is_some_and(|(_, group)| group == mapped_sequence) {
                            coverage.pending_authored.remove(ordinal);
                        }
                        if let Some((reason, group)) = blocker {
                            blocked[reason as usize] += 1;
                            blocker_groups[group] += 1;
                            if group == authored_args::BLOCKER_GROUPS - 1
                                && text_mnemonic(action) == "Rustc"
                            {
                                let (file_origins, subset) = omission.mixed_rustc_file_shape();
                                rustc_mixed_file_shapes[file_origins] += 1;
                                rustc_mixed_file_shapes[4] += u32::from(subset);
                                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                                if subset && first_mixed_recipe.is_none() {
                                    first_mixed_recipe = Some((ordinal, action));
                                }
                            }
                            if group == MAPPED_DEPSET_BLOCKER {
                                let family = text_mnemonic(action);
                                let in_census = samples.note_single_mapped_depset(family);
                                if family == cargo_manifest_inputs::FAMILY {
                                    cargo_operands.insert(ordinal);
                                    if in_census {
                                        samples.cargo_manifest_inputs.observe(
                                            action.spawn_spec().expect("authored Spawn"),
                                            ordinal,
                                            &coordinate,
                                        );
                                    }
                                    // Select the first surviving Cargo omission after the proof pass.
                                    return;
                                }
                            }
                            if group == file_blocker {
                                file_owners.insert(ordinal);
                            } else if group != mapped_sequence {
                                first_partial.get_or_insert((ordinal, reason.reason()));
                            }
                        } else {
                            completed += 1;
                            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                            if let Some(probe) = cargo_probe.as_deref_mut().and_then(|probe| probe.terminal_work.as_mut()) {
                                probe.whole_recipes.insert(ordinal);
                            }
                        }
                    }
                },
            );
            let mut saved_authored = authored_args::AuthoredSavings::default();
            let authored = match authored {
                Ok((authored, saved)) => {
                    saved_authored = saved;
                    coverage.spawn_recipe -= completed;
                    samples.authored_counts = blocked;
                    samples.authored_blocker_groups = blocker_groups;
                    samples.rustc_mixed_file_shapes = rustc_mixed_file_shapes;
                    if let Some((ordinal, reason)) = first_partial {
                        samples.note(Omission::SpawnRecipe, Some(ordinal), reason);
                    }
                    Some(authored)
                }
                Err((ordinal, error)) => {
                    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                    if let Some(probe) = cargo_probe.as_deref_mut().and_then(|probe| probe.terminal_work.as_mut()) {
                        probe.whole_recipes = PendingActions::default();
                    }
                    samples.note(Omission::AuthoredRefusal, ordinal, refusal_reason(error));
                    if let Some(first) = first_pending {
                        samples.note(
                            Omission::SpawnRecipe,
                            Some(first),
                            "authored_args_receipt_unavailable",
                        );
                    }
                    None
                }
            };
            let authored_usage = authored
                .as_ref()
                .map(GraphReceiptWriter::finished_usage)
                .transpose()?;
            let old_authored_cost = saved_authored.total();
            let mut remaining = authored_usage.map(|(authored_visits, authored_bytes)| {
                (
                    visits - authored_visits - old_authored_cost.0,
                    bytes - authored_bytes - old_authored_cost.1,
                )
            });
            let mut fields = self.finish_fields(
                fields,
                remaining.as_mut(),
                evaluation,
                &mut coverage,
                &mut samples,
                saved_authored.literals != (0, 0),
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                cargo_probe.as_deref_mut().and_then(|probe| probe.terminal_work.as_mut()),
            )?;
            let fields_marker = output.len();
            let mut cpp_completion = None;
            let mut cpp_refusal = None;
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            let mut mixed_recipe_report = None;
            if let Some(mut authored) = authored {
                let mut remaining = remaining.expect("checked authored writer");
                if file_owners.first().is_some() {
                    let mut ordinal = 0u32;
                    let mut first_refusal = None;
                    for owner in evaluation.analyses() {
                        let start = ordinal;
                        ordinal +=
                            u32::try_from(owner.actions().len()).expect("bounded declarations");
                        for action_ordinal in start..ordinal {
                            if remaining.0 == 0
                                || remaining.1 == 0
                                || !file_owners.contains(action_ordinal)
                            {
                                continue;
                            }
                            let frame = (|| {
                                let action = &owner.actions()[(action_ordinal - start) as usize];
                                let id = action.context().owner().artifact_owner();
                                let Some(output) = action.outputs().first() else {
                                    return Err(GraphReceiptError::Unsupported(
                                        "unbound File depset owner",
                                    ));
                                };
                                if !self.producers.get(&(id, output)).is_some_and(|producer| {
                                    producer.ordinal == action_ordinal
                                        && std::ptr::eq(producer.declaration, action)
                                }) {
                                    return Err(GraphReceiptError::Unsupported(
                                        "unbound File depset owner",
                                    ));
                                }
                                plain_file_owner::admit(owner, &mut remaining.0)
                            })();
                            let committed = match frame {
                                Ok(frame) => authored.try_supplement_within(
                                    plain_file_owner::SUPPLEMENT,
                                    &mut remaining,
                                    |row| frame.write(row, action_ordinal, &coordinate),
                                )?,
                                Err(error) => Err(error),
                            };
                            match committed {
                                Ok(()) => {
                                    file_owners.remove(action_ordinal);
                                    coverage.spawn_recipe -= 1;
                                    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                                    if let Some(probe) = cargo_probe.as_deref_mut().and_then(|probe| probe.terminal_work.as_mut()) {
                                        probe.whole_recipes.insert(action_ordinal);
                                    }
                                    samples.authored_counts[file_blocker] -= 1;
                                    samples.authored_blocker_groups[file_blocker] -= 1;
                                }
                                Err(error) => {
                                    first_refusal.get_or_insert((
                                        action_ordinal,
                                        plain_file_owner::refusal(error),
                                    ));
                                }
                            }
                        }
                        if remaining.0 == 0 || remaining.1 == 0 {
                            break;
                        }
                    }
                    if let Some(ordinal) = file_owners.first() {
                        let reason = first_refusal
                            .filter(|site| site.0 == ordinal)
                            .map_or("file_depset_owner_residual", |site| site.1);
                        samples.note(Omission::SpawnRecipe, Some(ordinal), reason);
                    }
                }
                if !duplicate_mapper_owner && let Some((ordinal, action)) = selected_mapper_owner {
                    // The selected mapper operand is partial evidence. Other
                    // callbacks and owner slots still require independent proof.
                    let mapper = self.try_rust_file_mapper_owner(
                        &mut authored,
                        &mut remaining,
                        ordinal,
                        action,
                    )?;
                    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                    if mapper.0 && let Some(work) = cargo_probe.as_deref_mut().and_then(|probe| probe.terminal_work.as_mut()) {
                        work.mapper = Some((ordinal, mapper.1));
                    }
                    #[cfg(not(all(test, feature = "installed-cquery-diagnostic")))]
                    let _ = mapper;
                }
                // The authored pass left exactly the remaining mapped-sequence
                // candidates in its original bitmap. Skip non-candidate actions
                // by owner ranges, paying the bitmap, owner, and binding reads.
                if coverage.pending_authored.first().is_some() {
                    let pending = &mut coverage.pending_authored;
                    let mut first_refusal = None;
                    let mut candidate = pending.next_charged(0, &mut remaining.0);
                    let mut start = 0;
                    'owners: for owner in evaluation.analyses() {
                        if candidate.is_none() || remaining.0 == 0 || remaining.1 == 0 {
                            break;
                        }
                        remaining.0 -= 1;
                        let actions = owner.actions();
                        let end =
                            start + u32::try_from(actions.len()).expect("bounded declarations");
                        while let Some(ordinal) = candidate.filter(|&ordinal| ordinal < end) {
                            if remaining.0 == 0 || remaining.1 == 0 {
                                break 'owners;
                            }
                            remaining.0 -= 1;
                            let action = &actions[(ordinal - start) as usize];
                            match self.try_configured_sequence_mapper(
                                &mut authored,
                                &mut remaining,
                                ordinal,
                                action,
                            )? {
                                Ok(()) => {
                                    coverage.spawn_recipe -= 1;
                                    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                                    if let Some(probe) = cargo_probe.as_deref_mut().and_then(|probe| probe.terminal_work.as_mut()) {
                                        probe.whole_recipes.insert(ordinal);
                                    }
                                    samples.authored_counts[mapped_sequence] -= 1;
                                    samples.authored_blocker_groups[mapped_sequence] -= 1;
                                }
                                Err(error) => {
                                    let reason = match error {
                                        GraphReceiptError::Unsupported(
                                            "configured_mapper_proof_limit",
                                        ) => "configured_mapper_proof_limit",
                                        GraphReceiptError::Unsupported(
                                            "configured_mapper_invalid_proof",
                                        ) => "configured_mapper_invalid_proof",
                                        _ => refusal_reason(error),
                                    };
                                    first_refusal.get_or_insert((ordinal, reason));
                                }
                            }
                            pending.remove(ordinal);
                            candidate = pending.next_charged(ordinal + 1, &mut remaining.0);
                        }
                        start = end;
                    }
                    if let Some((ordinal, reason)) = first_refusal.or_else(|| {
                        pending
                            .first()
                            .map(|ordinal| (ordinal, "configured_mapper_residual"))
                    }) {
                        samples.note(Omission::SpawnRecipe, Some(ordinal), reason);
                    }
                }
                let mut seeds = prerequisite_capture
                    .as_ref()
                    .is_some_and(Result::is_ok)
                    .then(PendingActions::default);
                let mut seeds_complete = false;
                roots = requested_roots::capture_with_seeds(
                    evaluation,
                    &self.producers,
                    &mut remaining,
                    |seed| match seed {
                        requested_roots::OrdinarySeed::Producer(ordinal) => {
                            if let Some(seeds) = seeds.as_mut() {
                                seeds.insert(ordinal);
                            }
                        }
                        requested_roots::OrdinarySeed::Complete => seeds_complete = true,
                    },
                );
                prerequisites = prerequisite_capture.take().map(|capture| {
                    let capture = capture.map_err(|error| ("capture", error))?;
                    if !seeds_complete {
                        return Err((
                            "seeds",
                            GraphReceiptError::Unsupported("requested prerequisite seeds"),
                        ));
                    }
                    let seeds = seeds.expect("capture owns seed table");
                    let offered = remaining;
                    let required = capture.settlement_cost(&seeds);
                    let mut balances = [None; 4];
                    let result = capture.close(
                        evaluation,
                        &self.producers,
                        seeds,
                        &mut remaining,
                        cache_rustc.ordinal(),
                        &mut balances,
                        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                        &mut samples.prerequisite_family_work,
                        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                        &mut samples.prerequisite_walk_work,
                        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                        &mut samples.prerequisite_provider_work,
                    );
                    if balances[0].is_some() {
                        balances[3] = Some([remaining.0, remaining.1]);
                        samples.prerequisite_capture_balances = Some(balances);
                    }
                    if result.is_err() {
                        samples.prerequisite_capture_settlement =
                            Some([offered.0, offered.1, required.0, required.1]);
                    }
                    result
                });
                // Tag 5/6 are partial proofs. Preserve the first ordinary
                // omission before consuming this bitmap as a retry roster.
                samples.note_remaining_cargo(&cargo_operands);
                let cargo_ready = roots.is_ok() && !matches!(&prerequisites, Some(Err(_)));
                let deferred_cargo = if cargo_ready {
                    write_cargo_operands(
                        evaluation,
                        &mut cargo_operands,
                        &self.producers,
                        &mut authored,
                        &mut remaining,
                        &mut samples,
                        cargo_manifest_inputs::CargoOperandPass::Legacy,
                        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                        cargo_probe.as_deref_mut(),
                    )?
                } else {
                    (0, false)
                };
                let mut dirname_binding = None;
                if roots.is_ok()
                    && !matches!(&prerequisites, Some(Err(_)))
                    && !duplicate_mapper_owner
                    && let Some((ordinal, action)) = selected_mapper_owner
                {
                    // All preceding proofs saw the former authored usage.
                    let mut dirname_allowance = saved_authored.mapped;
                    let committed = rustc_mapper::try_write_selected_crate_dirname_binding(
                        evaluation, action, ordinal, &mut authored, &mut dirname_allowance,
                    )?;
                    dirname_binding = Some((ordinal, committed, [
                        saved_authored.mapped.0 - dirname_allowance.0, saved_authored.mapped.1 - dirname_allowance.1,
                    ]));
                }
                // All legacy authored rows, including tag 7, already have
                // their original paid order. Only the genuinely remaining
                // ordinary allowance can fund a new canonical Cargo row.
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                let normalized_offer = remaining;
                if deferred_cargo.0 != 0 && deferred_cargo.1 && remaining.0 != 0 && remaining.1 != 0 {
                    write_cargo_operands(
                        evaluation,
                        &mut cargo_operands,
                        &self.producers,
                        &mut authored,
                        &mut remaining,
                        &mut samples,
                        cargo_manifest_inputs::CargoOperandPass::Canonical,
                        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                        cargo_probe.as_deref_mut(),
                    )?;
                }
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                if cargo_ready && let Some(probe) = cargo_probe.as_deref_mut() {
                    probe.after_pass = Some(remaining);
                    probe.normalized_admission = Some((deferred_cargo.0, deferred_cargo.1, normalized_offer, remaining));
                }
                let mut literal_pool = saved_authored.literals;
                if roots.is_ok()
                    && !matches!(&prerequisites, Some(Err(_)))
                    && literal_pool != (0, 0)
                {
                    // Earlier consumers have settled. Offer the unused
                    // aggregate only after both required proofs succeeded.
                    let ordinary_offer = if matches!(&prerequisites, Some(Ok(_))) {
                        remaining
                    } else {
                        (0, 0)
                    };
                    let offered = (
                        literal_pool.0.checked_add(ordinary_offer.0)
                            .ok_or(GraphReceiptError::Limit(GraphReceiptLimit::Visits))?,
                        literal_pool.1.checked_add(ordinary_offer.1)
                            .ok_or(GraphReceiptError::Limit(GraphReceiptLimit::Bytes))?,
                    );
                    let mut cpp_remaining = offered;
                    let result = self.complete_cpp_cohort(
                        evaluation, &mut coverage, &samples.cpp_owner, &mut cpp_remaining,
                    );
                    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                    let attempted = !matches!(&result, Ok(None));
                    match result {
                        Ok(Some(completed)) => {
                            let linked = fields.try_supplement_within(
                                CPP_COMPLETION_SUPPLEMENT, &mut cpp_remaining, |row| {
                                    row.field(1, |value| value.bytes(&completed.sha256))?;
                                    row.field(2, |value| value.u64(completed.rows as u64))
                                },
                            )?;
                            match linked {
                                Ok(()) => {
                                    let cohort = samples.cpp_owner.queued;
                                    let legacy_closed = samples.cpp_owner.closed;
                                    let recovered = cohort - legacy_closed;
                                    coverage.other -= recovered as usize;
                                    samples.retire_completed_cpp_samples();
                                    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                                    if let Some(work) = cargo_probe.as_deref_mut().and_then(|probe| probe.terminal_work.as_mut()) {
                                        for (closed, pending) in work.cpp_closed.0.iter_mut().zip(&coverage.pending_cpp_owner.0) {
                                            *closed |= *pending;
                                        }
                                    }
                                    cpp_completion = Some((cohort, legacy_closed, recovered));
                                }
                                Err(error) => cpp_refusal = Some(CppEscrowRefusal {
                                    phase: "outer_link",
                                    #[cfg(all(test, feature = "installed-cquery-diagnostic", feature = "native-probe-observer"))]
                                    callback: None,
                                    error,
                                    used: [
                                        offered.0 - cpp_remaining.0,
                                        offered.1 - cpp_remaining.1,
                                    ],
                                }),
                            }
                        }
                        Ok(None) => {}
                        Err(refusal) => cpp_refusal = Some(refusal),
                    }
                    let _spent = settle_cpp_completion(
                        &mut literal_pool, &mut remaining, offered, cpp_remaining,
                    );
                    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                    if ordinary_offer != (0, 0) && attempted {
                        if let Some(probe) = cargo_probe.as_deref_mut() {
                            probe.cpp_completion_budget =
                                Some([[ordinary_offer.0, ordinary_offer.1], _spent[0], _spent[1]]);
                        } else if _spent[1] != [0, 0] {
                            // The old diagnostic alone cannot attest a debit
                            // against the independently observed prior balance.
                            cpp_refusal = None;
                        }
                    }
                }
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                let mixed_recipe_probe = first_mixed_recipe.map(|(ordinal, action)| {
                    let balances = [[literal_pool.0, literal_pool.1], [remaining.0, remaining.1]];
                    let (writer_visits, writer_bytes) = authored.finished_usage()?;
                    // Include the section trailer in used bytes, as the
                    // terminal receipt and optional trial both do.
                    let writer = [
                        [writer_visits, writer_bytes],
                        [authored.visit_usage().1 - writer_visits,
                            authored.encoded_byte_usage().1 - writer_bytes],
                    ];
                    let offered = (
                        literal_pool.0.checked_add(remaining.0)
                            .ok_or(GraphReceiptError::Limit(GraphReceiptLimit::Visits))?,
                        literal_pool.1.checked_add(remaining.1)
                            .ok_or(GraphReceiptError::Limit(GraphReceiptLimit::Bytes))?,
                    );
                    let ready = roots.is_ok() && matches!(&prerequisites, Some(Ok(_)));
                    let mut budget = WitnessBudget::new(offered.0, offered.1);
                    let (stage, outcome, body) = if ready {
                        rust_owner::observe_post_cpp_operands(ordinal, action, &self.producers, &mut budget)
                    } else {
                        ("prerequisites", "unavailable", None)
                    };
                    let spent = settle_cpp_completion(
                        &mut literal_pool, &mut remaining, offered, budget.remaining(),
                    );
                    Ok::<_, GraphReceiptError>((ordinal, balances, spent, stage, outcome, body, writer))
                }).transpose()?;
                let authored = authored.finish()?;
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                if let Some(probe) = cargo_probe.as_deref_mut().and_then(|probe| probe.terminal_work.as_mut()) {
                    probe.authored = Some(authored);
                }
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                if let Some(probe) = mixed_recipe_probe {
                    mixed_recipe_report = Some((probe, authored.sha256));
                }
                output.push_str(
                    &authored.terminal_json(GraphReceiptVerb::Aquery, authored_args::SECTION)?,
                );
                if roots.is_ok() {
                    cache_rustc::append_completed(
                        &cache_rustc,
                        &self.declarations.sha256,
                        self.action_count,
                        prerequisites.as_ref().and_then(|result| result.as_ref().ok()),
                        &mut output,
                    );
                }
                // Literal savings are a separate future whole-recipe pool.
                // They were withheld from legacy proof admission and tag 7.
                let (visits, bytes) = saved_authored.literals;
                if visits != 0 {
                    writeln!(output, concat!(
                        r#"{{"slug_aquery_rustc_authored_pool":{{"version":1,"escrow":[{},{}],"#,
                        r#""authored_sha256":"{}"}}}}"#,
                    ), visits, bytes, hex::encode(authored.sha256)).unwrap();
                }
                if let Some((ordinal, committed, [visits, bytes])) = dirname_binding {
                    writeln!(
                        output,
                        concat!(
                            r#"{{"slug_aquery_rustc_dirname_binding":{{"version":1,"action":{},"committed":{}"#,
                            r#","escrow":[{},{}],"spent":[{},{}],"authored_sha256":"{}"}}}}"#,
                        ),
                        ordinal, committed, saved_authored.mapped.0, saved_authored.mapped.1, visits, bytes,
                        hex::encode(authored.sha256),
                    ).unwrap();
                }
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                if let Some(CargoCallbackProbe {
                    ordinal,
                    witness: Some(witness),
                    ..
                }) = cargo_probe.as_deref()
                {
                    writeln!(
                        output,
                        r#"{{"slug_test_cargo_callback":[{ordinal},"{}","{}"]}}"#,
                        hex::encode(witness),
                        hex::encode(authored.sha256),
                    )
                    .unwrap();
                }
            }
            let fields = fields.finish()?;
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            if let Some(work) = cargo_probe.as_deref_mut().and_then(|probe| probe.terminal_work.as_mut()) {
                work.final_fields = Some(fields);
            }
            output.insert_str(
                fields_marker,
                &fields.terminal_json(GraphReceiptVerb::Aquery, FIELD_SECTION)?,
            );
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            if let Some(((ordinal, balances, spent, stage, outcome, body, writer), authored)) =
                mixed_recipe_report
            {
                let row = serde_json::json!([
                    ordinal, balances, spent, stage, outcome, body,
                    hex::encode(authored), hex::encode(fields.sha256), writer,
                ]);
                let line = format!("{{\"slug_test_aquery_rustc_recipe_work\":{row}}}");
                if line.len() <= 512 {
                    writeln!(output, "{line}").unwrap();
                }
            }
            if let Some((cohort, legacy_closed, recovered)) = cpp_completion {
                writeln!(
                    output,
                    concat!(
                        r#"{{"slug_aquery_cpp_completion":{{"version":1,"cohort":{},"legacy_closed":{},"#,
                        r#""recovered":{},"remaining":0,"fields_sha256":"{}"}}}}"#,
                    ),
                    cohort, legacy_closed, recovered, hex::encode(fields.sha256),
                ).unwrap();
            }
            if let Some(refusal) = cpp_refusal {
                refusal.append(&mut output);
            }
        }
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        if let Some(work) = cargo_probe.as_deref_mut().and_then(|probe| probe.terminal_work.as_mut())
            && let Ok(roots) = &roots
        {
            let commitments = roots.commitments();
            let mut digest = Sha256::new();
            digest.update(b"slug-aquery-expanded-requested-roots-v1");
            digest.update((commitments.len() as u64).to_be_bytes());
            for commitment in commitments {
                digest.update(commitment);
            }
            work.roots = Some((commitments.len(), digest.finalize().into()));
        }
        requested_roots::append_terminal(&mut output, &self.declarations.sha256, roots);
        match (prerequisites, prerequisite_capture) {
            (Some(Ok((proof, _))), _) => proof.append_terminal(&self.declarations.sha256, &mut output),
            (Some(Err((phase, error))), _) => {
                samples.prerequisite_capture_refusal = Some((phase, refusal_reason(error)));
            }
            (None, Some(Err(error))) => {
                samples.prerequisite_capture_refusal = Some(("capture", refusal_reason(error)));
            }
            (None, Some(Ok(_))) => {
                samples.prerequisite_capture_refusal = Some(("residual", "residual_unavailable"));
            }
            (None, None) => {}
        }
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        if let Some(probe) = cargo_probe.as_deref_mut().and_then(|probe| probe.terminal_work.as_mut()) {
            probe.coverage = [coverage.spawn_recipe, coverage.inherited, coverage.resources,
                coverage.manifests, coverage.callbacks, coverage.other];
        }
        writeln!(output, concat!(
            r#"{{"slug_graph_coverage":{{"version":{},"verb":"aquery","input_roles_unprojected":{},"#,
            r#""extra_cpp_input_sources_unprojected":0,"spawn_recipe_details_unprojected":{},"#,
            r#""inherited_environment_values_unprojected":{},"spawn_resources_unprojected":{},"#,
            r#""manifest_contents_unprojected":{},"build_info_callbacks_unprojected":{},"#,
            r#""other_action_fields_unprojected":{}}}}}"#,
        ), GRAPH_RECEIPT_VERSION, self.input_roles_unprojected,
           coverage.spawn_recipe, coverage.inherited, coverage.resources, coverage.manifests, coverage.callbacks, coverage.other).unwrap();
        rustc_parameter.append_terminal(&mut output, &self.declarations.sha256, self.action_count);
        #[cfg(all(test, feature = "native-probe-observer"))]
        let runtime_owner = samples.cpp_owner.dynamic_runtime.take();
        samples.append(
            &mut output,
            evaluation.analyses().flat_map(|node| node.actions()),
        );
        #[cfg(all(test, feature = "native-probe-observer"))]
        if let Some((runtime_owner, locator)) = runtime_owner {
            writeln!(
                output,
                r#"{{"slug_test_cpp_runtime_owner":{runtime_owner}}}"#
            )
            .unwrap();
            if let Some(locator) = locator {
                let line = format!(r#"{{"slug_test_cpp_original_locator":{locator}}}"#);
                if line.len() <= 512 && output.len() + line.len() + 1 <= 16 << 10 {
                    writeln!(output, "{line}").unwrap();
                }
            }
        }
        Ok(output)
    }

    fn complete_cpp_cohort(
        &self,
        evaluation: &BuildCommandEvaluation,
        coverage: &mut FieldCoverage,
        old: &CppOwnerProgress,
        budget: &mut (usize, usize),
    ) -> Result<Option<GraphReceiptDigest>, CppEscrowRefusal> {
        if old.primary != 0
            || old.queued <= old.closed
            || coverage.other < (old.queued - old.closed) as usize
            || budget.0 == 0
            || budget.1 == 0
        {
            return Ok(None);
        }
        let Some(mut values) = coverage.cpp_owner_values.take() else {
            return Ok(None);
        };
        let Some(primary_counts) = values.primary_definition_counts() else {
            return Ok(None);
        };
        let setup = |error| CppEscrowRefusal {
            phase: "setup", error, used: [0, 0],
            #[cfg(all(test, feature = "installed-cquery-diagnostic", feature = "native-probe-observer"))]
            callback: None,
        };
        // Leave room for the enclosing fields supplement. The output
        // link spends precisely what it writes from this same allowance.
        let work = budget.0.checked_sub(8)
            .ok_or_else(|| setup(GraphReceiptError::Limit(GraphReceiptLimit::Visits)))?;
        let bytes = budget.1.checked_sub(96)
            .ok_or_else(|| setup(GraphReceiptError::Limit(GraphReceiptLimit::Bytes)))?;
        let count = old.queued as usize;
        let mut writer = GraphReceiptWriter::new(
            GraphReceiptVerb::Aquery,
            "aquery_completed_cpp_owner_v2",
            GraphReceiptLimits::new(count + 1, work, bytes, 16),
        )
        .map_err(setup)?;
        let mut phase = "scan";
        // Selection is paid in the next private owner frame, or directly
        // against the optional offer if the scan cannot reach that frame.
        let mut unrecorded_scan = 0;
        #[cfg(all(test, feature = "installed-cquery-diagnostic", feature = "native-probe-observer"))]
        let mut callback = None;
        let attempt = (|| {
            let pending = &coverage.pending_cpp_owner;
            let range_scan = pending.ranges_within_full_scan(self.action_count, count);
            writer.record(1, |row| {
                if range_scan {
                    row.charge_shape_visits(pending.0.len())?;
                    if pending.0.iter().map(|bits| bits.count_ones() as usize).sum::<usize>() != count {
                        return Err(GraphReceiptError::Unsupported("inexact C++ owner cohort"));
                    }
                } else {
                    let (analyses, upper) = evaluation.analyses().size_hint();
                    if upper != Some(analyses) {
                        return Err(GraphReceiptError::Unsupported("unbounded C++ owner scan"));
                    }
                    row.charge_shape_visits(analyses + self.action_count + count)?;
                }
                phase = "setup";
                row.field(1, |value| value.bytes(&self.declarations.sha256))?;
                row.field(2, |value| value.u32(old.queued))?;
                let primary_counts = primary_counts.map(u32::to_be_bytes);
                row.field(3, |value| value.bytes(primary_counts.as_flattened()))?;
                phase = "rewind";
                let before = row.remaining_visits();
                let mut available = before;
                let result = values.begin_owner_completion(&mut available);
                row.charge_shape_visits(before - available)?;
                result
            })?;

            let mut owners = evaluation.analyses().map(|node| node.actions());
            let mut selected = PendingActionRanges::default();
            let mut full = (!range_scan).then(|| {
                evaluation.analyses().flat_map(|node| node.actions()).enumerate()
                    .filter_map(|(ordinal, action)| {
                        let ordinal = ordinal as u32;
                        pending.contains(ordinal).then_some((ordinal, action))
                    })
            });
            for _ in 0..count {
                phase = "scan";
                let (ordinal, action) = if let Some(full) = full.as_mut() {
                    full.next().ok_or(GraphReceiptError::Unsupported("incomplete C++ configured cohort"))?
                } else {
                    let (visits, limit) = writer.visit_usage();
                    // One top-level Record visit precedes the deferred scan charge.
                    let offered = (limit - visits).saturating_sub(1);
                    let mut remaining = offered;
                    let result = selected.next(pending, &mut owners, &mut remaining);
                    unrecorded_scan = offered - remaining;
                    result?
                };
                if action.cpp_compile_spec().is_none()
                    || !self.cpp_producer_bound(ordinal, action)
                {
                    return Err(GraphReceiptError::Unsupported("inexact C++ owner cohort"));
                }
                let mut owner_phase = CppOwnerPhase::Frame;
                // This entire writer is private until the ordinary fields link
                // commits. The record uses the tag-2 frame's depth directly and
                // any failed partial row debits this private writer's counters.
                let result = write_pending_owner_frame(&mut writer, &mut unrecorded_scan, |row| {
                    values.write_additional_owner(row, ordinal, action.context(), &mut owner_phase)
                });
                if let Err(error) = result {
                    phase = owner_phase.name();
                    #[cfg(all(test, feature = "installed-cquery-diagnostic", feature = "native-probe-observer"))]
                    if owner_phase == CppOwnerPhase::ConfiguredCallback {
                        callback = values.take_configured_callback_stop().map(|stop| (ordinal, stop));
                    }
                    return Err(error);
                }
                if values.recipe_omission().is_some() {
                    phase = "owner_coverage";
                    return Err(GraphReceiptError::Unsupported("incomplete C++ owner values"));
                }
            }
            phase = "scan";
            if full.as_mut().is_some_and(|full| full.next().is_some()) {
                return Err(GraphReceiptError::Unsupported("inexact C++ owner cohort"));
            }
            phase = "seal";
            writer.finished_usage()
        })();
        let (visits, bytes) = match attempt {
            Ok(used) => used,
            Err(error) => {
                let used = [
                    writer.visit_usage().0 + unrecorded_scan,
                    writer.encoded_byte_usage().0,
                ];
                budget.0 -= used[0];
                budget.1 -= used[1];
                return Err(CppEscrowRefusal {
                    phase, error, used,
                    #[cfg(all(test, feature = "installed-cquery-diagnostic", feature = "native-probe-observer"))]
                    callback,
                });
            }
        };
        budget.0 -= visits;
        budget.1 -= bytes;
        writer.finish().map(Some).map_err(|error| CppEscrowRefusal {
            phase: "seal", error, used: [visits, bytes],
            #[cfg(all(test, feature = "installed-cquery-diagnostic", feature = "native-probe-observer"))]
            callback: None,
        })
    }

    fn cpp_producer_bound(&self, ordinal: u32, action: &ConfiguredAction) -> bool {
        let owner = action.context().owner().artifact_owner();
        action.outputs().first().is_some_and(|output| {
            self.producers.get(&(owner, output)).is_some_and(|producer| {
                producer.ordinal == ordinal
                    && producer.slot == 0
                    && std::ptr::eq(producer.declaration, action)
            })
        })
    }

    fn finish_fields(
        &self,
        mut writer: GraphReceiptWriter,
        remaining: Option<&mut (usize, usize)>,
        evaluation: &BuildCommandEvaluation,
        coverage: &mut FieldCoverage,
        samples: &mut OmissionSamples,
        keep_primary: bool,
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))] mut terminal_work: Option<&mut TerminalWorkProbe>,
    ) -> Result<GraphReceiptWriter, GraphReceiptError> {
        let pending = &coverage.pending_cpp_owner;
        let Some(first) = pending.first() else {
            return Ok(writer);
        };
        let Some(remaining) = remaining else {
            samples.note(
                Omission::Other,
                Some(first),
                "cpp_compile_owner_authored_receipt_unavailable",
            );
            samples.cpp_owner.first_refusal =
                Some((first, CppOwnerPhase::AuthoredReceipt, "unavailable"));
            return Ok(writer);
        };
        let mut values = coverage
            .cpp_owner_values
            .take()
            .expect("committed C++ field proofs");
        if keep_primary && samples.cpp_owner.primary == 0 {
            values.bookmark_primary();
        }
        for (ordinal, action) in evaluation
            .analyses()
            .flat_map(|node| node.actions())
            .enumerate()
        {
            let ordinal = ordinal as u32;
            if !pending.contains(ordinal) {
                continue;
            }
            samples.cpp_owner.attempted += 1;
            let owner = action.context().owner().artifact_owner();
            let bound = action.outputs().first().is_some_and(|output| {
                self.producers
                    .get(&(owner, output))
                    .is_some_and(|producer| {
                        producer.ordinal == ordinal && std::ptr::eq(producer.declaration, action)
                    })
            });
            let mut phase = CppOwnerPhase::Frame;
            let result = if bound {
                writer.try_supplement_within(cpp_values::OWNER_SUPPLEMENT, remaining, |row| {
                    values.write_additional_owner(row, ordinal, action.context(), &mut phase)
                })?
            } else {
                phase = CppOwnerPhase::ProducerBinding;
                Err(GraphReceiptError::Unsupported("unbound C++ action context"))
            };
            if let Err(error) = result {
                let reason = refusal_reason(error);
                samples.cpp_owner.first_refusal = Some((ordinal, phase, reason));
                samples.note(Omission::Other, Some(ordinal), reason);
                // The failed trial may have assigned uncommitted ordinals.
                // The late consumer must retire the entire legacy suffix
                // back to the ordinary primary bookmark before any reuse.
                break;
            }
            for site in values.take_omission_sites() {
                samples.note_cpp(ordinal, site);
            }
            if let Some(refusal) = values.take_function_refusal() {
                samples
                    .cpp_owner
                    .first_function
                    .get_or_insert((ordinal, refusal));
            }
            #[cfg(all(test, feature = "native-probe-observer"))]
            if let Some((definition, origin)) = values.take_dynamic_runtime_callback()
                && samples.cpp_owner.dynamic_runtime.is_none()
            {
                samples.cpp_owner.dynamic_runtime =
                    Some(cpp_values::observe_dynamic_runtime_owner(
                        ordinal,
                        definition,
                        &origin,
                        action.context(),
                    ));
            }
            if let Some(reason) = values.recipe_omission() {
                samples.cpp_owner.open += 1;
                samples.note(Omission::Other, Some(ordinal), reason);
            } else {
                samples.cpp_owner.closed += 1;
                coverage.other -= 1;
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                if let Some(work) = terminal_work.as_deref_mut() {
                    work.cpp_closed.insert(ordinal);
                }
            }
        }
        if values.primary_definition_counts().is_some()
            && samples.cpp_owner.closed < samples.cpp_owner.queued
        {
            coverage.cpp_owner_values = Some(values);
        }
        Ok(writer)
    }
}

#[cfg(test)]
pub(super) fn file_depset_owner_for_test(
    owner: &slug_analysis_v2::ConfiguredNodeResult,
    mut remaining: (usize, usize),
) -> (GraphReceiptDigest, Result<(), GraphReceiptError>, usize) {
    let initial_work = remaining.0;
    let mut writer = GraphReceiptWriter::new(
        GraphReceiptVerb::Aquery,
        authored_args::SECTION,
        GraphReceiptLimits::new(1, 8192, 65536, 16),
    )
    .unwrap();
    writer
        .record(1, |row| row.field(1, |value| value.text("baseline")))
        .unwrap();
    let result = match plain_file_owner::admit(owner, &mut remaining.0) {
        Ok(frame) => writer
            .try_supplement_within(plain_file_owner::SUPPLEMENT, &mut remaining, |row| {
                frame.write(row, 0, &|_| None)
            })
            .unwrap(),
        Err(error) => Err(error),
    };
    (writer.finish().unwrap(), result, initial_work - remaining.0)
}

#[cfg(all(
    test,
    feature = "installed-cquery-diagnostic",
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
pub(in crate::runtime) fn check_pinned_file_mapper_owner(
    evaluation: &BuildCommandEvaluation,
    action: &ConfiguredAction,
) -> Result<(), &'static str> {
    let declarations = declarations(evaluation).map_err(|_| "pinned_stdlib_declarations")?;
    let primary = action.outputs().first().ok_or("pinned_stdlib_primary")?;
    let ordinal = declarations
        .producers
        .get(&(action.context().owner().artifact_owner(), primary))
        .ok_or("pinned_stdlib_producer")?
        .ordinal;
    let mut writer = GraphReceiptWriter::new(
        GraphReceiptVerb::Aquery,
        authored_args::SECTION,
        GraphReceiptLimits::new(1, 16_384, 65_536, 16),
    )
    .map_err(|_| "pinned_stdlib_writer")?;
    writer
        .record(1, |row| row.field(1, |value| value.u32(ordinal)))
        .map_err(|_| "pinned_stdlib_base")?;
    match declarations.try_rust_file_mapper_owner(
        &mut writer,
        &mut (16_000, 65_000),
        ordinal,
        action,
    ) {
        Ok((true, Some([2, 4]))) => Ok(()),
        Ok((true, _)) => Err("pinned_out_dir_supplement"),
        _ => Err("pinned_stdlib_supplement"),
    }
}

const FIELD_SECTION: &str = "aquery_action_fields";
const CPP_COMPLETION_SUPPLEMENT: u16 = 3;

#[derive(Clone, Copy)]
#[repr(usize)]
enum Omission {
    SpawnRecipe,
    Inherited,
    Resources,
    Manifests,
    Callbacks,
    Other,
    FieldRefusal,
    AuthoredRefusal,
    CppOriginal,
    CppNative,
    CppFilesToRun,
}

const SAMPLE_CATEGORIES: [&str; 11] = [
    "spawn_recipe_details_unprojected",
    "inherited_environment_values_unprojected",
    "spawn_resources_unprojected",
    "manifest_contents_unprojected",
    "build_info_callbacks_unprojected",
    "other_action_fields_unprojected",
    "field_receipt_refusal",
    "authored_args_refusal",
    "other_action_fields_unprojected",
    "other_action_fields_unprojected",
    "other_action_fields_unprojected",
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum OmissionReason {
    Fixed(&'static str),
    Cpp(cpp_values::CppOmissionSite),
}

impl std::fmt::Display for OmissionReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Fixed(reason) => f.write_str(reason),
            Self::Cpp(site) => std::fmt::Display::fmt(site, f),
        }
    }
}

const MAPPED_DEPSET_FAMILY_SLOTS: usize = 4;
const MAPPED_DEPSET_BLOCKER: usize = authored_args::BlockedRecipe::MappedDepset as usize;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum CppOwnerPhase {
    AuthoredReceipt,
    ProducerBinding,
    Frame,
    Context,
    Definitions,
    ConfiguredCallback,
    FrozenAliases,
}

impl CppOwnerPhase {
    fn name(self) -> &'static str {
        match self {
            Self::AuthoredReceipt => "authored_receipt",
            Self::ProducerBinding => "producer_binding",
            Self::Frame => "frame",
            Self::Context => "context",
            Self::Definitions => "definitions",
            Self::ConfiguredCallback => "configured_callback",
            Self::FrozenAliases => "frozen_aliases",
        }
    }
}

fn settle_cpp_completion(
    literals: &mut (usize, usize),
    ordinary: &mut (usize, usize),
    offered: (usize, usize),
    remaining: (usize, usize),
) -> [[usize; 2]; 2] {
    let visits = offered.0 - remaining.0;
    let bytes = offered.1 - remaining.1;
    let literal = [visits.min(literals.0), bytes.min(literals.1)];
    let residual = [visits - literal[0], bytes - literal[1]];
    literals.0 -= literal[0];
    literals.1 -= literal[1];
    ordinary.0 -= residual[0];
    ordinary.1 -= residual[1];
    [literal, residual]
}

#[test]
fn cpp_completion_settles_each_dimension_literal_first() {
    let settle = |left| {
        let mut literals = (20, 40);
        let mut ordinary = (80, 60);
        let debits = settle_cpp_completion(&mut literals, &mut ordinary, (100, 100), left);
        (debits, literals, ordinary)
    };
    assert_eq!(settle((100, 100)), ([[0, 0], [0, 0]], (20, 40), (80, 60)));
    assert_eq!(settle((79, 61)), ([[20, 39], [1, 0]], (0, 1), (79, 60)));
    assert_eq!(settle((81, 59)), ([[19, 40], [0, 1]], (1, 0), (80, 59)));
    assert_eq!(settle((0, 0)), ([[20, 40], [80, 60]], (0, 0), (0, 0)));
}

#[test]
fn cpp_completion_writer_exact_and_one_short_debit_both_lanes() {
    let make_writer = || {
        let mut writer = GraphReceiptWriter::new(
            GraphReceiptVerb::Aquery,
            "cpp_completion_budget_test",
            GraphReceiptLimits::new(1, 1024, 4096, 16),
        ).unwrap();
        writer.record(1, |row| row.field(1, |value| value.u32(7))).unwrap();
        writer
    };
    let frame = |writer: &mut GraphReceiptWriter, allowance: &mut (usize, usize)| {
        writer.try_supplement_within(CPP_COMPLETION_SUPPLEMENT, allowance, |row| {
            row.field(1, |value| value.bytes(&[42; 32]))?;
            row.field(2, |value| value.u64(8))
        }).unwrap()
    };
    let mut reference = make_writer();
    let mut ample = (1024, 4096);
    assert_eq!(frame(&mut reference, &mut ample), Ok(()));
    let expected = reference.finish().unwrap().sha256;
    let exact = (1024 - ample.0, 4096 - ample.1);
    let baseline = make_writer().finish().unwrap().sha256;
    for (offered, error) in [
        (exact, None),
        ((exact.0 - 1, exact.1), Some(GraphReceiptLimit::Visits)),
        ((exact.0, exact.1 - 1), Some(GraphReceiptLimit::Bytes)),
    ] {
        let mut writer = make_writer();
        let mut remaining = offered;
        assert_eq!(frame(&mut writer, &mut remaining), error.map_or(Ok(()), |limit| {
            Err(GraphReceiptError::Limit(limit))
        }));
        let mut literal = (1, 1);
        let mut ordinary = (offered.0 - 1, offered.1 - 1);
        let [literal_debit, ordinary_debit] =
            settle_cpp_completion(&mut literal, &mut ordinary, offered, remaining);
        assert_eq!(literal_debit, [1, 1]);
        assert_eq!(ordinary_debit, [offered.0 - remaining.0 - 1, offered.1 - remaining.1 - 1]);
        assert_eq!(ordinary, remaining);
        assert_eq!(writer.finish().unwrap().sha256, if error.is_none() { expected } else { baseline });
    }
}

struct CppEscrowRefusal {
    #[cfg(all(test, feature = "installed-cquery-diagnostic", feature = "native-probe-observer"))]
    callback: Option<(u32, cpp_values::ConfiguredCallbackStop)>,
    phase: &'static str,
    error: GraphReceiptError,
    used: [usize; 2],
}

impl CppEscrowRefusal {
    fn append(self, output: &mut String) {
        let Self {
            phase, error, used: [visits, bytes],
            #[cfg(all(test, feature = "installed-cquery-diagnostic", feature = "native-probe-observer"))]
            callback,
        } = self;
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        writeln!(
            output,
            r#"{{"slug_test_cpp_completion_refusal":["{}","{}",{},{}]}}"#,
            phase,
            match error {
                GraphReceiptError::Unsupported("C++ callable witness limit") => "witness_limit",
                error => refusal_reason(error),
            },
            visits, bytes,
        ).unwrap();
        #[cfg(all(test, feature = "installed-cquery-diagnostic", feature = "native-probe-observer"))]
        if let Some((action, stop)) = callback {
            let owner = stop.owner.map(|owner| (owner.phase, owner.entry, owner.left, owner.refused));
            let evidence = serde_json::json!([
                [visits, bytes], action, stop.definition, stop.part, stop.offered, stop.spent, owner,
            ]);
            let line = format!(r#"{{"slug_test_cpp_configured_callback_stop":{evidence}}}"#);
            // Keep this optional marker inside the terminal evidence envelope.
            if line.len() <= 288 && output.len() + line.len() + 1 <= 12 << 10 {
                writeln!(output, "{line}").unwrap();
            }
        }
        #[cfg(not(all(test, feature = "installed-cquery-diagnostic")))]
        let _ = (output, phase, error, visits, bytes);
    }
}

#[derive(Default)]
struct CppOwnerProgress {
    primary: u32,
    queued: u32,
    attempted: u32,
    closed: u32,
    open: u32,
    first_refusal: Option<(u32, CppOwnerPhase, &'static str)>,
    first_function: Option<(u32, cpp_values::CppFunctionRefusal)>,
    #[cfg(all(test, feature = "native-probe-observer"))]
    dynamic_runtime: Option<(serde_json::Value, Option<serde_json::Value>)>,
}

impl CppOwnerProgress {
    fn observed(&self) -> bool {
        self.primary != 0 || self.queued != 0
    }

    fn append(&self, output: &mut String) {
        if !self.observed() {
            return;
        }
        let before = output.len();
        write!(
            output,
            concat!(
                r#","cpp_owner":{{"primary":{},"queued":{},"attempted":{},"closed":{},"open":{}"#,
                r#","first_refusal":"#,
            ),
            self.primary, self.queued, self.attempted, self.closed, self.open,
        )
        .unwrap();
        if let Some((ordinal, phase, reason)) = self.first_refusal {
            write!(
                output,
                r#"{{"ordinal":{ordinal},"phase":"{}","reason":"{reason}"}}"#,
                phase.name(),
            )
            .unwrap();
        } else {
            output.push_str("null");
        }
        // This scalar census has its own output bound and cannot evict Cargo
        // or the existing samples. It does not enter a graph writer.
        if output.len() - before + 1 > 256 {
            output.truncate(before);
            return;
        }
        if let Some((ordinal, refusal)) = &self.first_function {
            let before = output.len();
            // Action, definition, predicate, owner, original slot, source
            // span, captured shape, and the exact root member digest.
            write!(
                output,
                r#","first_function":[{ordinal},{},"{}","{}",{},{},{},{},{},{},{},"#,
                refusal.definition,
                refusal.reason,
                refusal.domain,
                refusal.original,
                refusal.span.start,
                refusal.span.end,
                refusal.parameters,
                refusal.captures,
                refusal.globals,
                refusal
                    .dependencies
                    .map_or_else(|| "null".to_owned(), |n| n.to_string()),
            )
            .unwrap();
            if let Some(source) = refusal.source {
                write!(output, r#""{}"]"#, hex::encode(source)).unwrap();
            } else {
                output.push_str("null]");
            }
            if output.len() - before > 256 {
                output.truncate(before);
            }
        }
        output.push('}');
    }
}

#[derive(Default)]
struct OmissionSamples {
    rows: [Option<(Option<u32>, OmissionReason)>; SAMPLE_CATEGORIES.len()],
    authored_counts: [u32; authored_args::BLOCKED_RECIPE_KEYS.len()],
    authored_blocker_groups: [u32; authored_args::BLOCKER_GROUPS],
    rustc_mixed_file_shapes: [u32; 5],
    mapped_depset_families: [Option<(CompactString, u32)>; MAPPED_DEPSET_FAMILY_SLOTS],
    mapped_depset_other: u32,
    cargo_manifest_inputs: cargo_manifest_inputs::Census,
    cpp_owner: CppOwnerProgress,
    prerequisite_capture_refusal: Option<(&'static str, &'static str)>,
    prerequisite_capture_settlement: Option<[usize; 4]>,
    prerequisite_capture_balances: Option<PrerequisiteBalances>,
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    prerequisite_family_work: PrerequisiteFamilyWork,
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    prerequisite_walk_work: Option<[usize; 2]>,
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    prerequisite_provider_work: PrerequisiteProviderWork,
}

impl OmissionSamples {
    fn note_single_mapped_depset(&mut self, family: &str) -> bool {
        if valid_diagnostic_family(family)
            && let Some(slot) = self.mapped_depset_families.iter_mut().find(|slot| {
                slot.as_ref()
                    .is_none_or(|(name, _)| name.as_str() == family)
            })
        {
            slot.get_or_insert_with(|| (family.into(), 0)).1 += 1;
            true
        } else {
            self.mapped_depset_other += 1;
            false
        }
    }

    #[cfg(test)]
    fn account_cargo_proof(&mut self, outcome: cargo_manifest_inputs::CargoProofOutcome) {
        self.account_cargo_attempt(outcome, cargo_manifest_inputs::CargoOperandPass::Legacy);
    }

    fn account_cargo_attempt(
        &mut self,
        outcome: cargo_manifest_inputs::CargoProofOutcome,
        pass: cargo_manifest_inputs::CargoOperandPass,
    ) {
        use cargo_manifest_inputs::CargoProofOutcome;
        use cargo_manifest_inputs::Disposition;

        if !self
            .mapped_depset_families
            .iter()
            .flatten()
            .any(|(name, _)| name.as_str() == cargo_manifest_inputs::FAMILY)
        {
            return;
        }
        let (committed, callback) = match outcome {
            CargoProofOutcome::Refused(..) | CargoProofOutcome::Deferred(..) => (false, false),
            CargoProofOutcome::Operand => (true, false),
            CargoProofOutcome::Callback(disposition, ..) => {
                debug_assert!(matches!(
                    disposition,
                    Disposition::RootNode
                        | Disposition::RootOccurrence
                        | Disposition::ChildNode
                        | Disposition::ChildOccurrence
                ));
                (true, true)
            }
        };
        match pass {
            cargo_manifest_inputs::CargoOperandPass::Legacy => {
                self.cargo_manifest_inputs.note_operand_proof(committed);
            }
            cargo_manifest_inputs::CargoOperandPass::Canonical => {
                self.cargo_manifest_inputs.note_normalized_proof(committed, callback);
            }
        }
    }

    fn note_remaining_cargo(&mut self, candidates: &PendingActions) {
        if let Some(ordinal) = candidates.first() {
            self.note(
                Omission::SpawnRecipe,
                Some(ordinal),
                authored_args::BlockedRecipe::MappedDepset.reason(),
            );
        }
    }

    fn note(&mut self, category: Omission, ordinal: Option<u32>, reason: &'static str) {
        self.note_reason(category, ordinal, OmissionReason::Fixed(reason));
    }

    fn retire_completed_cpp_samples(&mut self) {
        for category in [Omission::CppOriginal, Omission::CppNative, Omission::CppFilesToRun] {
            self.rows[category as usize] = None;
        }
        let general = &mut self.rows[Omission::Other as usize];
        if matches!(
            general,
            Some((_, OmissionReason::Fixed(reason))) if reason.starts_with("cpp_compile_")
        ) {
            *general = None;
        }
    }

    fn note_cpp(&mut self, ordinal: u32, site: cpp_values::CppOmissionSite) {
        use cpp_values::CppOmissionSite;
        let category = match site {
            CppOmissionSite::Original(_) => Omission::CppOriginal,
            CppOmissionSite::Native(_) => Omission::CppNative,
            CppOmissionSite::FilesToRun { .. } => Omission::CppFilesToRun,
        };
        self.note_reason(category, Some(ordinal), OmissionReason::Cpp(site));
    }

    fn note_reason(&mut self, category: Omission, ordinal: Option<u32>, reason: OmissionReason) {
        let slot = &mut self.rows[category as usize];
        if slot.is_none_or(|(previous, _)| ordinal < previous) {
            *slot = Some((ordinal, reason));
        }
    }

    fn append<'a>(self, output: &mut String, actions: impl Iterator<Item = &'a ConfiguredAction>) {
        let mut samples = SAMPLE_CATEGORIES
            .into_iter()
            .zip(self.rows)
            .filter_map(|(category, sample)| {
                sample.map(|(ordinal, reason)| (ordinal, category, reason))
            })
            .collect::<Vec<_>>();
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        let membership = self.prerequisite_provider_work.membership;
        #[cfg(not(all(test, feature = "installed-cquery-diagnostic")))]
        let membership = [0u32; 2];
        if samples.is_empty()
            && self.prerequisite_capture_refusal.is_none()
            && self.prerequisite_capture_balances.is_none()
            && !self.cpp_owner.observed()
            && membership == [0; 2]
        {
            return;
        }
        // The whole-field refusal suppresses all other samples, so at most
        // ten rows reach the wire. Stable sorting preserves C++ site order.
        samples.sort_by_key(|(ordinal, category, _)| (*ordinal, *category));
        let mut actions = actions.enumerate().peekable();
        let start = output.len();
        write!(
            output,
            r#"{{"slug_graph_omissions":{{"version":{},"verb":"aquery""#,
            GRAPH_RECEIPT_VERSION
        )
        .unwrap();
        if let Some((phase, reason)) = self.prerequisite_capture_refusal {
            write!(
                output,
                concat!(
                    r#","prerequisite_capture_phase":"{}""#,
                    r#","prerequisite_capture_refusal":"{}""#,
                ),
                phase, reason
            )
            .unwrap();
        }
        let controls = output.len();
        output.push_str(r#","samples":["#);
        for (index, (ordinal, category, reason)) in samples.into_iter().enumerate() {
            if index != 0 {
                output.push(',');
            }
            write!(
                output,
                r#"{{"category":"{category}","reason":"{reason}","ordinal":"#
            )
            .unwrap();
            if let Some(ordinal) = ordinal {
                while actions
                    .peek()
                    .is_some_and(|(index, _)| *index < ordinal as usize)
                {
                    actions.next();
                }
                let family = actions
                    .peek()
                    .filter(|(index, _)| *index == ordinal as usize)
                    .map_or("Other", |(_, action)| diagnostic_family(action));
                write!(output, "{ordinal},\"family\":\"{family}\"}}").unwrap();
            } else {
                output.push_str("null,\"family\":null}");
            }
        }
        output.push(']');
        if self.authored_counts.iter().any(|&count| count != 0) {
            output.push_str(r#","counts":{"#);
            for (index, (key, count)) in authored_args::BLOCKED_RECIPE_KEYS
                .into_iter()
                .zip(self.authored_counts)
                .enumerate()
            {
                if index != 0 {
                    output.push(',');
                }
                write!(output, r#""{key}":{count}"#).unwrap();
            }
            output.push('}');
            let before_groups = output.len();
            output.push_str(r#","authored_blocker_groups":{"single":["#);
            let mixed = authored_args::BLOCKER_GROUPS - 1;
            for (index, count) in self.authored_blocker_groups[..mixed].iter().enumerate() {
                if index != 0 {
                    output.push(',');
                }
                write!(output, "{count}").unwrap();
            }
            write!(
                output,
                r#"],"mixed":{}}}"#,
                self.authored_blocker_groups[mixed]
            )
            .unwrap();
            // A full original sidecar keeps its existing samples and counts.
            if output.len() - start + "}}\n".len() > 2_048 {
                output.truncate(before_groups);
            } else if self.authored_blocker_groups[MAPPED_DEPSET_BLOCKER] != 0 {
                let before_families = output.len();
                output.push_str(r#","map_each_depset_only":{"by_family":{"#);
                for (index, (name, count)) in self
                    .mapped_depset_families
                    .into_iter()
                    .flatten()
                    .filter(|(_, count)| *count != 0)
                    .enumerate()
                {
                    if index != 0 {
                        output.push(',');
                    }
                    write!(output, r#""{name}":{count}"#).unwrap();
                }
                write!(output, r#"}},"other":{}"#, self.mapped_depset_other).unwrap();
                let before_cargo = output.len();
                self.cargo_manifest_inputs
                    .append(output, start + 2_048 - "}}}\n".len());
                if output.len() - start + "}}}\n".len() > 2_048 {
                    output.truncate(before_cargo);
                }
                output.push('}');
                if output.len() - start + "}}\n".len() > 2_048 {
                    output.truncate(before_families);
                }
            }
            if output.len() != before_groups && self.rustc_mixed_file_shapes != [0; 5] {
                let before_shapes = output.len();
                let [neither, evaluator, raw, both, subset] = self.rustc_mixed_file_shapes;
                write!(
                    output,
                    r#","rustc_mixed_file_shapes":[{neither},{evaluator},{raw},{both},{subset}]"#
                )
                .unwrap();
                if output.len() - start + "}}\n".len() > 2_048 {
                    output.truncate(before_shapes);
                }
            }
        }
        if output.len() - start + "}}\n".len() > 2_048 {
            if self.prerequisite_capture_refusal.is_some()
                || self.prerequisite_capture_balances.is_some()
                || self.cpp_owner.observed()
                || membership != [0; 2]
            {
                output.truncate(controls);
                output.push_str(r#","samples":[]"#);
            } else {
                output.truncate(start);
                return;
            }
        }
        self.cpp_owner.append(output);
        let [singleton, fallback] = membership;
        if membership != [0; 2] {
            write!(
                output,
                r#","prerequisite_provider_membership":[{singleton},{fallback}]"#
            )
            .unwrap();
        }
        // Keep this bounded scalar suffix outside the existing sample limit.
        if let Some(
            [
                offered_visits,
                offered_bytes,
                required_visits,
                required_bytes,
            ],
        ) = self.prerequisite_capture_settlement
        {
            write!(
                output,
                r#","prerequisite_capture_settlement":[{offered_visits},{offered_bytes},{required_visits},{required_bytes}]"#,
            )
            .unwrap();
        }
        if let Some(balances) = self.prerequisite_capture_balances {
            output.push_str(r#","prerequisite_capture_balances":["#);
            for (index, balance) in balances.into_iter().enumerate() {
                if index != 0 {
                    output.push(',');
                }
                match balance {
                    Some([visits, bytes]) => write!(output, "[{visits},{bytes}]").unwrap(),
                    None => output.push_str("null"),
                }
            }
            output.push(']');
        }
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        if let Some([quoted, spent]) = self.prerequisite_walk_work {
            write!(output, r#","prerequisite_walk_work":[{quoted},{spent}]"#).unwrap();
        }
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        {
            let provider = self.prerequisite_provider_work;
            if provider.spent != [[0; 2]; 3] || provider.refusal.is_some() {
                write!(
                    output,
                    r#","prerequisite_provider_work":{}"#,
                    serde_json::json!({
                        "spent": provider.spent,
                        "refusal": provider.refusal,
                    }),
                )
                .unwrap();
            }
        }
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        if let Some((ordinal, family, visits, [a, b, c, d])) = self.prerequisite_family_work.refusal
        {
            write!(
                output,
                r#","prerequisite_family_refusal":[{ordinal},"{family}",{visits},[{a},{b},{c},{d}]]"#,
            )
            .unwrap();
        }
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        if self.prerequisite_family_work.coupled_hits != 0 {
            write!(
                output,
                r#","prerequisite_family_coupled_hits":{}"#,
                self.prerequisite_family_work.coupled_hits,
            )
            .unwrap();
        }
        output.push_str("}}\n");
    }
}

fn valid_diagnostic_family(mnemonic: &str) -> bool {
    mnemonic.len() <= 48
        && mnemonic
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphabetic)
        && mnemonic
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

fn diagnostic_family(action: &ConfiguredAction) -> &str {
    let mnemonic = text_mnemonic(action);
    if valid_diagnostic_family(mnemonic) {
        mnemonic
    } else if action.spawn_spec().is_some() {
        "Spawn"
    } else {
        "Other"
    }
}

fn refusal_reason(error: GraphReceiptError) -> &'static str {
    match error {
        GraphReceiptError::InvalidSection => "invalid_section",
        GraphReceiptError::FieldOrder => "field_order",
        GraphReceiptError::SequenceLength => "sequence_length",
        GraphReceiptError::Limit(GraphReceiptLimit::Rows) => "row_limit",
        GraphReceiptError::Limit(GraphReceiptLimit::Visits) => "visit_limit",
        GraphReceiptError::Limit(GraphReceiptLimit::Bytes) => "byte_limit",
        GraphReceiptError::Limit(GraphReceiptLimit::Depth) => "depth_limit",
        GraphReceiptError::Unsupported(_) => "unsupported_field",
    }
}

/// Receives one call per ordinary unfiltered action. The ordinal joins the
/// declaration receipt. Rendered buffers are borrowed, with a bounded set of
/// retained native identity guards held through receipt completion.
pub(super) struct ActionFields<'a> {
    producers: Arc<Producers<'a>>,
    writer: Option<GraphReceiptWriter>,
    ordinal: u32,
    coverage: FieldCoverage,
    rustc_parameter: RustcParameterProjection,
    cache_rustc: cache_rustc::Projection,
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(super) rustc_call_range: Option<RustcCallRangeProbe<'a>>,
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(super) rustc_wrapper: Option<rustc_wrapper::Probe<'a>>,
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    family_declarations: [u8; 32],
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(super) family_command: Option<std::rc::Rc<std::cell::RefCell<dyn FamilyCommandObserver + 'a>>>,
    manifest_layout: ManifestLayoutReceipt,
    cpp_values: Option<cpp_values::CppValues>,
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub(in crate::runtime) enum CppWordOrigin {
    Literal, Source, Object, Dotd, Seed, Include, QuoteInclude, SystemInclude,
    FrameworkInclude, Sysroot, ForcedInclude, ToolchainDirectory, Unknown, PreprocessorDefine, UserCompileFlag,
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
impl CppWordOrigin {
    pub(super) const MAX_WORDS: usize = 65_536;

    pub(super) fn from_chunks(chunks: &[slug_build_api_v2::cc_features::CcStringChunk], literal_user_flag: bool) -> Self {
        use slug_build_api_v2::cc_features::CcStringChunk::{Literal, RelativePath, Variable};
        match chunks {
            [Variable(name)] => match name.as_str() {
                "source_file" => Self::Source,
                "output_file" => Self::Object,
                "dependency_file" => Self::Dotd,
                "quote_include_paths" => Self::QuoteInclude,
                "system_include_paths" => Self::SystemInclude,
                "includes" => Self::ForcedInclude,
                "user_compile_flags" if literal_user_flag => Self::UserCompileFlag,
                _ => Self::Unknown,
            },
            [Literal(prefix), Variable(name)] => match (prefix.as_str(), name.as_str()) {
                ("-frandom-seed=", "output_file") => Self::Seed,
                ("-I", "include_paths") => Self::Include,
                ("-F", "framework_include_paths") => Self::FrameworkInclude,
                ("--sysroot=", "sysroot") => Self::Sysroot,
                ("-D", "preprocessor_defines") => Self::PreprocessorDefine,
                _ => Self::Unknown,
            },
            [Literal(prefix), RelativePath(_)] if prefix.as_str() == "-B" => Self::ToolchainDirectory,
            values if !values.is_empty() && values.iter().all(|value| matches!(value, Literal(_))) => Self::Literal,
            _ => Self::Unknown,
        }
    }
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
pub(in crate::runtime) trait FamilyCommandObserver {
    fn wants_rustc_family(&self, _ordinal:u32) -> bool { false }
    fn admit_rustc_roles(&mut self, _ordinal:u32, _action:&ConfiguredAction, _argv:&[String]) -> FamilyRustcRolePlan { FamilyRustcRolePlan::default() }
    fn reserve_ordered_rustc(&mut self, _ordinal: u32) -> Option<rustc_wrapper::FamilyRequest> {
        None
    }
    fn rustc_family(
        &mut self,
        _ordinal: u32,
        _argv: &[String],
        _roles: &[FamilyRustcRole<'_>],
        _plan: FamilyRustcRolePlan,
        _paths: Option<Result<rustc_wrapper::FamilyPaths<'_>, &'static str>>,
    ) {
    }
    fn spawn(&mut self, ordinal:u32, action:&ConfiguredAction, argv:&[String],
        coordinate:&dyn Fn(&AnalysisArtifact)->Option<(u32,u32)>, cargo_authority:bool);
    fn cpp(&mut self, ordinal:u32, view:ConfiguredCppCompileActionView<'_>, options:&[CompactString],
        origins: Option<&[CppWordOrigin]>, coordinate:&dyn Fn(&AnalysisArtifact)->Option<(u32,u32)>);
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[derive(Default)]
pub(in crate::runtime) struct FamilyRustcRolePlan {
    pub(in crate::runtime) summary: bool,
    pub(in crate::runtime) wrapper: bool,
    pub(in crate::runtime) primary: bool,
    pub(in crate::runtime) compiler: Option<[usize; 2]>,
    pub(in crate::runtime) ordered: bool,
    pub(in crate::runtime) prior_summary: bool,
    pub(in crate::runtime) prior_roles: bool,
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
impl FamilyRustcRolePlan {
    /// Reserve both independent limits before walking the donor. The observer
    /// settles the unspent balance once, when it removes this pending action.
    pub(in crate::runtime) fn reserve_compiler(&mut self, work: &mut usize) {
        let Some(left) = work.checked_sub(2 * rustc_sysroot::VISITS) else {
            return;
        };
        *work = left;
        self.compiler = Some([rustc_sysroot::VISITS; 2]);
    }

    pub(in crate::runtime) fn settle_compiler(&mut self, work: &mut usize) {
        if let Some(remaining) = &mut self.compiler {
            // Leave the admission bit intact for the coverage report.
            let [admit, launch] = std::mem::take(remaining);
            *work += admit + launch;
        }
    }

    pub(in crate::runtime) fn evaluated(&self, role: usize) -> bool {
        match role {
            0 => self.wrapper,
            1 => self.compiler.is_some(),
            2..=7 => self.primary,
            _ => false,
        }
    }
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
pub(in crate::runtime) struct FamilyRustcRole<'a> {
    pub(in crate::runtime) position: u16,
    pub(in crate::runtime) role: &'static str,
    pub(in crate::runtime) producer: u32,
    pub(in crate::runtime) output: &'a ActionOutput,
}

#[derive(Default)]
struct FieldCoverage {
    spawn_recipe: usize,
    pending_authored: PendingActions,
    pending_cpp_owner: PendingActions,
    cpp_owner_values: Option<cpp_values::CppValues>,
    inherited: usize,
    resources: usize,
    resource_witnesses: resource_witness::ResourceSetWitnesses,
    manifests: usize,
    callbacks: usize,
    other: usize,
    samples: OmissionSamples,
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[derive(Clone, Copy)]
pub(in crate::runtime) struct RustcCallRangeRequest<'a> {
    action: &'a ConfiguredAction,
    ordinal: usize,
    primary: RustcSelectedCall,
    paired_dirname: Option<RustcSelectedCall>,
    observed_calls: RustcObservedCalls,
    source_crate_root: Option<RustcSourceCrateRoot<'a>>,
    contributor_words: bool,
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[derive(Clone, Copy)]
struct RustcSelectedCall {
    call: [usize; 2],
    cache_authority: Option<[u8; 32]>,
    extern_branch: Option<rustc_extern::Branch>,
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
pub(super) type RustcObservedCallRanges =
    [Option<std::ops::Range<usize>>; SpawnSpec::MAX_OBSERVED_ARGS_CALLS];

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[derive(Clone, Copy)]
pub(super) struct RustcObservedCalls {
    calls: [[usize; 2]; SpawnSpec::MAX_OBSERVED_ARGS_CALLS],
    len: usize,
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
impl RustcObservedCalls {
    fn new(first: [usize; 2]) -> Self {
        Self {
            calls: [first; SpawnSpec::MAX_OBSERVED_ARGS_CALLS],
            len: 1,
        }
    }

    pub(super) fn as_slice(&self) -> &[[usize; 2]] {
        &self.calls[..self.len]
    }

    fn insert(&mut self, call: [usize; 2]) -> Result<(), &'static str> {
        let slot = self
            .as_slice()
            .binary_search(&call)
            .err()
            .ok_or("duplicate_rustc_call_coordinate")?;
        if self.len == self.calls.len() {
            return Err("rustc_call_coordinate_limit");
        }
        self.calls.copy_within(slot..self.len, slot + 1);
        self.calls[slot] = call;
        self.len += 1;
        Ok(())
    }

    fn range(
        &self,
        ranges: &RustcObservedCallRanges,
        call: [usize; 2],
    ) -> Option<std::ops::Range<usize>> {
        let slot = self.as_slice().binary_search(&call).ok()?;
        ranges[slot].clone()
    }
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
pub(in crate::runtime) const CACHE_RUSTC_OWNER: &str = "@@//app/slug_reapi_cache_v2:slug_reapi_cache_v2";

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
impl<'a> RustcCallRangeRequest<'a> {
    pub(in crate::runtime) fn bootstrap(action: &'a ConfiguredAction, ordinal: usize, call: [usize; 2]) -> Self {
        Self {
            action,
            ordinal,
            primary: RustcSelectedCall { call, cache_authority: None, extern_branch: None },
            paired_dirname: None,
            observed_calls: RustcObservedCalls::new(call),
            source_crate_root: None,
            contributor_words: false,
        }
    }

    pub(in crate::runtime) fn cache_mapper(action: &'a ConfiguredAction, ordinal: usize,
        binding: &rustc_mapper::CrateDirnameBinding<'_>, extern_providers: Option<&slug_build_api_v2::ProviderCollection>) -> Result<Self, &'static str> {
        let spawn = action.spawn_spec().ok_or("rustc_cache_action")?;
        let owner = action.context().owner();
        let expected = CanonicalLabel::parse(CACHE_RUSTC_OWNER).expect("fixed cache Rustc label");
        if owner.label() != &expected || owner.configuration().kind() != slug_analysis_v2::ConfigurationKind::Target
            || spawn.mnemonic() != "Rustc"
        {
            return Err("rustc_cache_action");
        }
        let (call, authority, extern_branch) = if let Some(providers) = extern_providers {
            let bound = rustc_extern::bind(spawn, providers, binding)?;
            (bound.call, bound.authority, Some(bound.branch))
        } else {
            (binding.call, binding.cache_authority(spawn)?, None)
        };
        Ok(Self {
            action,
            ordinal,
            primary: RustcSelectedCall { call, cache_authority: Some(authority), extern_branch },
            paired_dirname: None,
            observed_calls: RustcObservedCalls::new(call),
            source_crate_root: None,
            contributor_words: false,
        })
    }

    pub(in crate::runtime) fn cache_pair(
        action: &'a ConfiguredAction,
        ordinal: usize,
        binding: &rustc_mapper::CrateDirnameBinding<'_>,
        providers: &slug_build_api_v2::ProviderCollection,
    ) -> Result<Self, &'static str> {
        let mut request = Self::cache_mapper(action, ordinal, binding, Some(providers))?;
        let [segment, extern_slot] = request.primary.call;
        let dirname_slot = extern_slot.checked_add(1).ok_or("rustc_cache_pair_order")?;
        if binding.call != [segment, dirname_slot] {
            return Err("rustc_cache_pair_order");
        }
        let spawn = action.spawn_spec().ok_or("rustc_cache_action")?;
        request.paired_dirname = Some(RustcSelectedCall {
            call: binding.call,
            cache_authority: Some(binding.cache_authority(spawn)?),
            extern_branch: None,
        });
        request.observe_range(binding.call)?;
        request.source_crate_root = pinned_rustc_source_crate_root(spawn, providers);
        if let Some(root) = request.source_crate_root {
            // A crowded optional observer may keep its older coordinates.
            // Such a root still requires the declaration join for the pair.
            let _ = request.observe_range(root.call);
        }
        Ok(request)
    }

    pub(in crate::runtime) fn with_contributor_words(mut self) -> Self {
        self.contributor_words = true;
        self
    }

    pub(in crate::runtime) fn observe_range(&mut self, call: [usize; 2]) -> Result<(), &'static str> {
        self.observed_calls.insert(call)
    }

    pub(in crate::runtime) fn ordinal(&self) -> usize {
        self.ordinal
    }
}

/// Authored roster only. Pair sites have independently observed roles. Other
/// rows describe retained operands and callbacks without assigning a File role.
#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
pub(super) fn retained_mapped_roster(
    command: &slug_build_api_v2::RetainedCommandLine,
    pair: &[[usize; 2]],
) -> Result<serde_json::Value, &'static str> {
    use rustc_mapper::PinnedFileMapper;

    const MAX_MAPPERS: usize = 8;
    const LIMIT: &str = "rustc_mapped_roster_limit";
    if command.segments().len() > 16 {
        return Err(LIMIT);
    }
    let mut calls_left = 256usize;
    let mut rows = Vec::with_capacity(MAX_MAPPERS);
    for (segment, part) in command.segments().iter().enumerate() {
        let RetainedCommandLineSegment::ArgsSnapshot(args) = part else {
            continue;
        };
        let calls = args.recipe().calls();
        calls_left = calls_left.checked_sub(calls.len()).ok_or(LIMIT)?;
        for (call, arg) in calls.iter().enumerate() {
            let (call_kind, vector) = match arg {
                RetainedArgCall::AddAll(vector) => ("add_all", vector),
                RetainedArgCall::AddJoined(vector) => ("add_joined", vector),
                RetainedArgCall::Scalar(_) => continue,
            };
            let RetainedVectorSource::Mapped { inputs, mapper, registration_location } =
                vector.source()
            else {
                continue;
            };
            if rows.len() == MAX_MAPPERS {
                return Err(LIMIT);
            }
            let (operand, raw_slots) = match inputs {
                RetainedArgsInputs::Sequence(items) => ("sequence", items.len()),
                RetainedArgsInputs::Depset(items) => ("native_depset", items.successors().len()),
                RetainedArgsInputs::PublishedDepset(items) => {
                    ("published_depset", items.depset().successors().len())
                }
            };
            let site = [segment, call];
            let retained = mapper.published_callable();
            let (kind, role) = match pair.iter().position(|&selected| selected == site) {
                Some(0) => ("extern", "proved"),
                Some(1) => ("dependency_dirname", "proved"),
                _ => {
                    let kind = match rustc_mapper::pinned_file_mapper(retained) {
                        Some(PinnedFileMapper::OutDir) => "out_dir",
                        Some(PinnedFileMapper::BinDir) => "bin_dir",
                        Some(PinnedFileMapper::Dirname) => match (
                            vector.options().before_each.as_deref(),
                            vector.options().format_each.as_deref(),
                        ) {
                            (Some("-L"), None) => "stdlib_dirname",
                            (None, Some("--sysroot=%s")) => "sysroot_dirname",
                            _ => "dirname",
                        },
                        None => match retained.node() {
                            CallableNode::Function(function)
                                if retained.original_slot().is_some()
                                    && function.code.source.data().reachable.len()
                                        <= rustc_mapper::MAX_MAPPER_SOURCE_ROWS
                                    && pinned_rustc_crate_root_mapper(&function.code) => "crate_root",
                            _ => "unknown",
                        },
                    };
                    (kind, "unproved")
                }
            };
            rows.push(serde_json::json!([
                site, call_kind, operand, raw_slots, kind, role, registration_location.is_some(),
            ]));
        }
    }
    Ok(serde_json::json!({"scope": "authored_mapped_calls", "rows": rows}))
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
pub(in crate::runtime) struct RustcCallRangeObservation {
    pub(in crate::runtime) report: serde_json::Value,
    pub(in crate::runtime) contributors: Result<Vec<u8>, &'static str>,
    pub(in crate::runtime) logical_sha256: Option<Result<[u8; 32], &'static str>>,
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
enum RustcMappedProjection {
    Dirname(rustc_contributors::Projection),
    Extern(rustc_extern::Projection),
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
pub(super) struct RustcCallRangeProbe<'a> {
    request: RustcCallRangeRequest<'a>,
    declarations_sha256: [u8; 32],
    mapped_batches: [Option<Result<RustcMappedProjection, &'static str>>; 2],
    cache_inputs: Option<Result<rustc_contributors::InputRoles, &'static str>>,
    file_roles: Option<Result<PreparedRustcFileRoles<'a>, GraphReceiptError>>,
    sysroot: Option<Result<rustc_sysroot::SysrootDonor<'a>, &'static str>>,
    result: Option<Result<RustcCallRangeObservation, &'static str>>,
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
impl<'a> RustcCallRangeProbe<'a> {
    fn new(
        mut request: RustcCallRangeRequest<'a>,
        declarations_sha256: [u8; 32],
        cache_inputs: Option<Result<rustc_contributors::InputRoles, &'static str>>,
    ) -> Self {
        let file_roles = request.paired_dirname
            .map(|_| PreparedRustcFileRoles::admit(&mut request));
        let sysroot = request.paired_dirname.map(|_| {
            let donor = rustc_sysroot::SysrootDonor::admit(request.action)?;
            request.observe_range(donor.call)?;
            Ok(donor)
        });
        Self {
            request,
            declarations_sha256,
            mapped_batches: [None, None],
            result: None,
            cache_inputs,
            file_roles,
            sysroot,
        }
    }

    pub(super) fn coordinates(&self, action: &ConfiguredAction) -> Option<RustcObservedCalls> {
        std::ptr::eq(action, self.request.action).then_some(self.request.observed_calls)
    }

    fn capture(
        &mut self,
        action: &ConfiguredAction,
        ordinal: u32,
        producers: &Producers<'_>,
        observed: Option<&ObservedSpawnArguments<'_>>,
        ranges: RustcObservedCallRanges,
        parameter: &RustcParameterProjection,
    ) {
        if self.result.is_some() {
            self.result = Some(Err("duplicate_rustc_call_render"));
            return;
        }
        self.result = Some((|| {
            if ordinal as usize != self.request.ordinal
                || !std::ptr::eq(action, self.request.action)
                || !action.outputs().first().is_some_and(|output| {
                    output.kind() == ActionOutputKind::File
                        && producers
                            .get(&(action.context().owner().artifact_owner(), output))
                            .is_some_and(|producer| {
                                producer.ordinal == ordinal
                                    && producer.slot == 0
                                    && std::ptr::eq(producer.declaration, action)
                            })
                })
            {
                return Err("rustc_call_declaration");
            }
            let observed = observed.ok_or("rustc_call_render_unavailable")?;
            let cache_parameter;
            let parameter = if self.request.primary.cache_authority.is_some() {
                cache_parameter = action.spawn_spec()
                    .and_then(|spec| spec.observe_forced_multiline_param(
                        observed.argv(), observed.segment_ends(),
                    ))
                    .ok_or("rustc_cache_forced_multiline_unavailable")?;
                &cache_parameter
            } else {
                let RustcParameterProjection::Observed(parameter, _) = parameter else {
                    return Err("rustc_call_parameter_unavailable");
                };
                parameter
            };
            let captured = RustcRenderedCalls {
                observed,
                parameter,
                declarations: &self.declarations_sha256,
                ordinal,
            };
            let cache_inputs = self.cache_inputs.take();
            let first_range = self.request.observed_calls.range(&ranges, self.request.primary.call);
            let second_range = self
                .request
                .paired_dirname
                .and_then(|call| self.request.observed_calls.range(&ranges, call.call));
            let [first_batch, second_batch] = std::mem::take(&mut self.mapped_batches);
            if self.request.paired_dirname.is_some()
                && first_range
                    .as_ref()
                    .zip(second_range.as_ref())
                    .is_none_or(|(first, second)| first.end != second.start)
            {
                return Err("rustc_cache_pair_range");
            }
            let first = captured.prove(self.request.primary, first_range, first_batch)?;
            if let Some(dirname) = self.request.paired_dirname {
                let second = captured.prove(dirname, second_range, second_batch)?;
                let source_declared = self.request.source_crate_root.is_some()
                    && cache_inputs.as_ref().is_some_and(Result::is_ok);
                let source_range = self.request.source_crate_root
                    .ok_or("rustc_source_root_registration")
                    .and_then(|root| captured.prove_source_root(
                        root,
                        self.request.observed_calls.range(&ranges, root.call),
                        source_declared,
                    ))
                    .unwrap_or_else(|reason| serde_json::json!({"status": "refused", "reason": reason}));
                let sysroot = self.sysroot.take().unwrap_or(Err("rustc_sysroot_registration"))
                    .and_then(|donor| {
                        let range = self.request.observed_calls.range(&ranges, donor.call);
                        donor.prove(&captured, range, producers)
                    })
                    .unwrap_or_else(|reason| serde_json::json!({"status": "refused", "reason": reason}));
                let file_roles = self.file_roles.take()
                    .unwrap_or(Err(GraphReceiptError::Unsupported("rustc_file_role_unavailable")))
                    .and_then(|roles| roles.prove(
                        &captured, self.request.observed_calls, &ranges, producers,
                    ))
                    .unwrap_or_else(|error| serde_json::json!({
                        "status": "refused",
                        "mask": 0,
                        "reason": match error {
                            GraphReceiptError::Unsupported(reason) => reason,
                            error => refusal_reason(error),
                        },
                    }));
                let roster = action
                    .spawn_spec()
                    .ok_or("rustc_call_roster_spawn")
                    .and_then(|spawn| {
                        retained_mapped_roster(
                            spawn.command_line(), &[self.request.primary.call, dirname.call],
                        )
                    })
                    .unwrap_or_else(|reason| serde_json::json!({"status": "refused", "reason": reason}));
                let arg_files = (|| {
                    let mut inputs = cache_inputs
                        .ok_or(GraphReceiptError::Unsupported("rustc_arg_file_input_rows"))?
                        .map_err(GraphReceiptError::Unsupported)?;
                    let spawn = action
                        .spawn_spec()
                        .ok_or(GraphReceiptError::Unsupported("rustc_arg_file_spawn"))?;
                    rustc_contributors::wrapper_arg_files(
                        spawn.command_line(),
                        ordinal,
                        &self.declarations_sha256,
                        producers,
                        &mut inputs,
                    )
                })();
                let arg_files = match arg_files {
                    Ok((coordinate, digest)) => serde_json::json!({
                        "status": "proved",
                        "coordinate": coordinate,
                        "sha256": hex::encode(digest.sha256),
                    }),
                    Err(error) => serde_json::json!({
                        "status": "refused",
                        "reason": match error {
                            GraphReceiptError::Unsupported(reason) => reason,
                            error => refusal_reason(error),
                        },
                    }),
                };
                Ok(RustcCallRangeObservation {
                    report: serde_json::json!({
                        "status": "observed",
                        "extern": first.report,
                        "dirname": second.report,
                        "auxiliary": {
                            "action": ordinal,
                            "declarations_sha256": hex::encode(self.declarations_sha256),
                            "mapped_roster": roster,
                            "wrapper_arg_files": arg_files,
                            "file_roles": file_roles,
                            "source_crate_root_range": source_range,
                            "sysroot_path_donor": sysroot,
                        },
                        "source_crate_root_declared_input": source_declared,
                    }),
                    contributors: second.contributors,
                    logical_sha256: self.request.contributor_words.then(||
                        rustc_wrapper::LogicalWords::digest(observed.argv(), |_| {})),
                })
            } else {
                Ok(first)
            }
        })());
    }

    pub(super) fn finish(self) -> Result<RustcCallRangeObservation, &'static str> {
        self.result.unwrap_or(Err("rustc_call_unrendered"))
    }
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
pub(in crate::runtime) const RUSTC_FILE_ROLE_VISITS: usize = 8192;

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[derive(Clone, Copy)]
enum RustcFileRoleProofPhase { Initial, Scratch, OwnerBody, StdlibRange, MemberCoordinate, OutDirRange, FinalFields, Finish }

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
impl RustcFileRoleProofPhase {
    fn limit_reason(self, limit: GraphReceiptLimit) -> &'static str {
        const CODES: [[&str; 4]; 8] = [
            ["rustc_stdlib_search_initial_rows", "rustc_stdlib_search_initial_visits", "rustc_stdlib_search_initial_bytes", "rustc_stdlib_search_initial_depth"],
            ["rustc_stdlib_search_scratch_rows", "rustc_stdlib_search_scratch_visits", "rustc_stdlib_search_scratch_bytes", "rustc_stdlib_search_scratch_depth"],
            ["rustc_stdlib_search_owner_rows", "rustc_stdlib_search_owner_visits", "rustc_stdlib_search_owner_bytes", "rustc_stdlib_search_owner_depth"],
            ["rustc_stdlib_search_range_rows", "rustc_stdlib_search_range_visits", "rustc_stdlib_search_range_bytes", "rustc_stdlib_search_range_depth"],
            ["rustc_stdlib_search_member_rows", "rustc_stdlib_search_member_visits", "rustc_stdlib_search_member_bytes", "rustc_stdlib_search_member_depth"],
            ["rustc_stdlib_search_out_dir_rows", "rustc_stdlib_search_out_dir_visits", "rustc_stdlib_search_out_dir_bytes", "rustc_stdlib_search_out_dir_depth"],
            ["rustc_stdlib_search_fields_rows", "rustc_stdlib_search_fields_visits", "rustc_stdlib_search_fields_bytes", "rustc_stdlib_search_fields_depth"],
            ["rustc_stdlib_search_finish_rows", "rustc_stdlib_search_finish_visits", "rustc_stdlib_search_finish_bytes", "rustc_stdlib_search_finish_depth"],
        ];
        CODES[self as usize][match limit { GraphReceiptLimit::Rows => 0, GraphReceiptLimit::Visits => 1, GraphReceiptLimit::Bytes => 2, GraphReceiptLimit::Depth => 3 }]
    }
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
struct PreparedRustcFileRoles<'a> {
    owner: rust_dirname_owner::RustFileMapperOwner<'a>,
    stdlib: [usize; 2],
    out_dir: [usize; 2],
    work_left: usize,
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
impl<'a> PreparedRustcFileRoles<'a> {
    fn admit(request: &mut RustcCallRangeRequest<'a>) -> Result<Self, GraphReceiptError> {
        Self::for_action(request.action, &mut request.observed_calls)
    }

    fn for_action(
        action: &'a ConfiguredAction,
        calls: &mut RustcObservedCalls,
    ) -> Result<Self, GraphReceiptError> {
        let view = slug_analysis_v2::ConfiguredSpawnActionView::from_configured_action(action)
            .map_err(GraphReceiptError::Unsupported)?;
        let mut work_left = RUSTC_FILE_ROLE_VISITS;
        let owner = rust_dirname_owner::admit(
            &view,
            &action.context().owner().artifact_owner(),
            &mut work_left,
        )?;
        let (stdlib, out_dir) = owner.range_coordinates();
        let out_dir = out_dir.ok_or(GraphReceiptError::Unsupported(
            "rustc_file_role_out_dir_registration",
        ))?;
        let mut selected = *calls;
        selected
            .insert(stdlib)
            .and_then(|()| selected.insert(out_dir))
            .map_err(GraphReceiptError::Unsupported)?;
        *calls = selected;
        Ok(Self {
            owner,
            stdlib,
            out_dir,
            work_left,
        })
    }

    fn prove(
        self,
        captured: &RustcRenderedCalls<'_>,
        calls: RustcObservedCalls,
        ranges: &RustcObservedCallRanges,
        producers: &Producers<'_>,
    ) -> Result<serde_json::Value, GraphReceiptError> {
        self.prove_with_members(
            &captured.logical(),
            calls,
            ranges,
            producers,
            &mut RustcFileRoleProofPhase::Initial,
            None,
        )
        .map(|(report, _, _)| report)
    }

    fn prove_with_members<'p>(
        self,
        captured: &RustcLogicalCalls<'_>,
        calls: RustcObservedCalls,
        ranges: &RustcObservedCallRanges,
        producers: &Producers<'p>,
        phase: &mut RustcFileRoleProofPhase,
        mut members: Option<&mut rustc_wrapper::PendingStdlibMembers<'p>>,
    ) -> Result<(serde_json::Value, [u8; 32], usize), GraphReceiptError> {
        use rust_dirname_owner::RenderedRustcFileRole;
        const SHAPE: GraphReceiptError = GraphReceiptError::Unsupported("rustc_file_role_shape");
        let Self {
            owner,
            stdlib,
            out_dir,
            work_left,
        } = self;
        let mut writer = GraphReceiptWriter::new(
            GraphReceiptVerb::Aquery,
            match captured.flags {
                RustcFlags::Forced(_) => "rustc_file_role_ranges_v1",
                RustcFlags::Bootstrap(_) => "rustc_bootstrap_file_role_ranges_v1",
            },
            GraphReceiptLimits::new(1, RUSTC_FILE_ROLE_VISITS, 128 << 10, 16),
        )?;
        let mut summary = None;
        writer.record(rust_dirname_owner::SUPPLEMENT, |row| {
            row.charge_shape_visits(RUSTC_FILE_ROLE_VISITS - work_left)?;
            let mut out_dir_work = 0;
            let bindings = owner.write_observed_bindings(
                row,
                captured.ordinal,
                &|artifact| declared_artifact_coordinate(producers, artifact),
                &mut out_dir_work,
                members
                    .as_deref_mut()
                    .map(|rows| move |file: &AnalysisArtifact| rows.bind(producers, file)),
                phase,
            )?;
            row.charge_shape_visits(out_dir_work)?;
            let offered = row.remaining_visits();
            let mut remaining = offered;
            *phase = RustcFileRoleProofPhase::StdlibRange;
            let (stdlib_span, stdlib_role) = RustcFileRoleRange::bind_with_members(
                captured,
                &bindings,
                stdlib,
                calls.range(ranges, stdlib),
                &mut remaining,
                |_, group, work| {
                    *phase = RustcFileRoleProofPhase::MemberCoordinate;
                    if let Some(members) = members.as_deref_mut() {
                        members.group(group, work)?;
                    }
                    *phase = RustcFileRoleProofPhase::StdlibRange;
                    Ok(())
                },
            )?;
            *phase = RustcFileRoleProofPhase::OutDirRange;
            let (out_dir_span, out_dir_role) = RustcFileRoleRange::bind(
                captured,
                &bindings,
                out_dir,
                calls.range(ranges, out_dir),
                &mut remaining,
            )?;
            row.charge_shape_visits(offered - remaining)?;
            *phase = RustcFileRoleProofPhase::FinalFields;
            let RenderedRustcFileRole::StdlibSpawnInput { files, directories } = stdlib_role else {
                return Err(SHAPE);
            };
            if out_dir_role != RenderedRustcFileRole::PrimaryOutDir {
                return Err(SHAPE);
            }
            row.field(10, |value| match captured.flags {
                RustcFlags::Forced(parameter) => value.record(1, |row| {
                    row.field(1, |value| value.bytes(captured.declarations))?;
                    row.field(2, |value| value.text(&parameter.path))?;
                    row.field(3, |value| value.text(&parameter.digest))?;
                    row.field(4, |value| value.text(&parameter.argv_sha256))
                }),
                RustcFlags::Bootstrap(digest) => value.record(2, |row| {
                    row.field(1, |value| value.bytes(captured.declarations))?;
                    row.field(2, |value| value.text(BOOTSTRAP_FLAGS))?;
                    row.field(3, |value| value.bytes(&digest))
                }),
            })?;
            row.field(11, |value| stdlib_span.write(value))?;
            row.field(12, |value| out_dir_span.write(value))?;
            row.field(13, |value| {
                value.bytes_parts([
                    &(files as u32).to_be_bytes(),
                    &(directories as u32).to_be_bytes(),
                ])
            })?;
            summary = Some((
                stdlib_span.positions,
                out_dir_span.positions,
                files,
                directories,
            ));
            Ok(())
        })?;
        *phase = RustcFileRoleProofPhase::Finish;
        let digest = writer.finish()?;
        let (stdlib, out_dir, files, directories) = summary.ok_or(SHAPE)?;
        Ok((
            serde_json::json!({
                "status": "proved",
                "mask": 3,
                "stdlib": [stdlib, [files, directories]],
                "out_dir": out_dir,
                "sha256": hex::encode(digest.sha256),
            }),
            digest.sha256,
            RUSTC_FILE_ROLE_VISITS - digest.visits,
        ))
    }
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
struct RustcFileRoleRange<'a> {
    positions: [u32; 6],
    words: &'a [String],
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
impl<'a> RustcFileRoleRange<'a> {
    fn bind(
        captured: &'a RustcLogicalCalls<'_>,
        bindings: &rust_dirname_owner::BoundRustcFileRoles<'_>,
        coordinate: [usize; 2],
        range: Option<std::ops::Range<usize>>,
        work: &mut usize,
    ) -> Result<(Self, rust_dirname_owner::RenderedRustcFileRole), GraphReceiptError> {
        Self::bind_with_members(captured,bindings,coordinate,range,work,|_,_,_|Ok(()))
    }

    fn bind_with_members(
        captured: &'a RustcLogicalCalls<'_>, bindings: &rust_dirname_owner::BoundRustcFileRoles<'_>,
        coordinate:[usize;2], range:Option<std::ops::Range<usize>>, work:&mut usize,
        visit:impl FnMut(&AnalysisArtifact,u16,&mut usize)->Result<(),GraphReceiptError>,
    ) -> Result<(Self,rust_dirname_owner::RenderedRustcFileRole),GraphReceiptError> {
        const RANGE: GraphReceiptError = GraphReceiptError::Unsupported("rustc_file_role_range");
        let range = range.ok_or(RANGE)?;
        let (lines, words) = captured
            .words(coordinate[0], range.clone())
            .map_err(GraphReceiptError::Unsupported)?;
        let role = bindings.verify_range_with_members(captured.observed, coordinate, range.clone(), work, visit)?;
        let mut positions = [0; 6];
        for (slot, position) in positions.iter_mut()
            .zip([coordinate[0], coordinate[1], range.start, range.end, lines.start, lines.end])
        {
            *slot = u32::try_from(position).map_err(|_| RANGE)?;
        }
        Ok((Self { positions, words }, role))
    }

    fn write(&self, value: GraphReceiptValue<'_>) -> Result<WrittenGraphValue, GraphReceiptError> {
        let positions = self.positions.map(u32::to_be_bytes);
        value.record(1, |row| {
            row.field(1, |value| value.bytes_parts(positions.each_ref().map(|position| &position[..])))?;
            row.field(2, |value| value.sequence(self.words.len(), |items| {
                for word in self.words {
                    items.item(|value| value.text(word))?;
                }
                Ok(())
            }))
        })
    }
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
struct RustcRenderedCalls<'a> {
    observed: &'a ObservedSpawnArguments<'a>,
    parameter: &'a ForcedMultilineParamCommitment,
    declarations: &'a [u8; 32],
    ordinal: u32,
}

// The bootstrap launcher uses two Args segments. The second can spill, but
// the logical render alone cannot prove a parameter path or emitted bytes.
#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
const BOOTSTRAP_FLAGS: &str = "conditional-multiline:@%s:argv[3..]";

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[derive(Clone, Copy)]
enum RustcFlags<'a> {
    Forced(&'a ForcedMultilineParamCommitment),
    Bootstrap([u8; 32]),
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
struct RustcLogicalCalls<'a> {
    observed: &'a ObservedSpawnArguments<'a>,
    flags: RustcFlags<'a>,
    declarations: &'a [u8; 32],
    ordinal: u32,
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
impl<'a> RustcRenderedCalls<'a> {
    fn logical(&self) -> RustcLogicalCalls<'a> {
        RustcLogicalCalls {
            observed: self.observed,
            flags: RustcFlags::Forced(self.parameter),
            declarations: self.declarations,
            ordinal: self.ordinal,
        }
    }
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
impl<'a> RustcLogicalCalls<'a> {
    // Called only after the typed executable, launch and spill policy
    // have been verified together by compiler_word_with_work.
    fn bootstrap(
        observed: &'a ObservedSpawnArguments<'a>,
        declarations: &'a [u8; 32],
        ordinal: u32,
    ) -> Result<Self, &'static str> {
        let argv = observed.argv();
        bootstrap_flag_words(argv, observed.segment_ends(), 1, 3..argv.len())?;
        let digest = rustc_wrapper::LogicalWords::digest(argv, |_| {})?;
        Ok(Self { observed, flags: RustcFlags::Bootstrap(digest), declarations, ordinal })
    }

    fn words(
        &self,
        segment: usize,
        range: std::ops::Range<usize>,
    ) -> Result<(std::ops::Range<usize>, &[String]), &'static str> {
        let argv = self.observed.argv();
        let ends = self.observed.segment_ends();
        match self.flags {
            RustcFlags::Forced(parameter) => rustc_parameter_words(argv, ends, parameter, segment, range),
            RustcFlags::Bootstrap(_) => bootstrap_flag_words(argv, ends, segment, range),
        }
    }
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
fn bootstrap_flag_words<'a>(
    argv: &'a [String],
    ends: &[usize],
    segment: usize,
    range: std::ops::Range<usize>,
) -> Result<(std::ops::Range<usize>, &'a [String]), &'static str> {
    if segment != 1
        || ends != [1, 3, argv.len()]
        || argv.get(1).map(String::as_str) != Some("--")
        || range.start < 3
        || range.is_empty()
    {
        return Err("rustc_bootstrap_flag_segment");
    }
    let words = argv.get(range.clone()).ok_or("rustc_call_argv_bounds")?;
    Ok((range.start - 3..range.end - 3, words))
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[test]
fn bootstrap_ranges_bind_only_the_conditional_flags_segment() {
    let mut argv = ["script", "--", "rustc", "root.rs", "-L", "dir"].map(str::to_owned);
    let ends = [1, 3, 6];
    let check = |ends: &[usize], segment, range| bootstrap_flag_words(&argv, ends, segment, range);
    assert_eq!(check(&ends, 1, 3..4), Ok((0..1, &argv[3..4])));
    assert_eq!(check(&ends, 1, 4..6), Ok((1..3, &argv[4..])));
    for (segment, range) in [(0, 1..3), (0, 3..4), (1, 2..4), (1, 3..3), (1, 4..7), (2, 4..6)] {
        assert!(check(&ends, segment, range).is_err());
    }
    for invalid in [&[1, 1, 3, 6][..], &[1, 2, 6], &[1, 3, 5], &[1, 3, 6, 6]] {
        assert!(check(invalid, 1, 3..4).is_err());
    }
    argv[1] = "--subst".into();
    assert!(bootstrap_flag_words(&argv, &ends, 1, 3..4).is_err());
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
impl RustcRenderedCalls<'_> {
    fn prove_source_root(
        &self,
        root: RustcSourceCrateRoot<'_>,
        range: Option<std::ops::Range<usize>>,
        declared: bool,
    ) -> Result<serde_json::Value, &'static str> {
        let range = range.ok_or("rustc_source_root_range")?;
        let word = rustc_source_root_word(
            self.observed.argv(), self.observed.segment_ends(), self.parameter,
            root, range.clone(), declared,
        )?;
        let mut budget = WitnessBudget::new(24, 16 << 10);
        let digest = (|| {
            let mut writer = WitnessWriter::new(&mut budget, b"slug-rustc-crate-root-spawn-source-v1")?;
            writer.bytes(self.declarations)?;
            writer.count(self.ordinal as usize)?;
            writer.count(0)?; // Bound primary output slot.
            writer.label(root.label)?;
            writer.tag(u8::from(root.registration.is_some()))?;
            if let Some(location) = root.registration {
                writer.text(location)?;
            }
            for position in [root.call[0], root.call[1], range.start, range.end, 0, 1] {
                writer.count(position)?;
            }
            writer.text(&self.parameter.path)?;
            writer.text(&self.parameter.digest)?;
            writer.text(&self.parameter.argv_sha256)?;
            writer.text(word)?;
            Ok::<_, WitnessError>(writer.finish())
        })().map_err(|_| "rustc_source_root_receipt_limit")?;
        Ok(serde_json::json!({
            "status": "proved",
            "role": "spawn_input_source",
            "positions": [root.call[0], root.call[1], range.start, range.end, 0, 1],
            "sha256": hex::encode(digest),
        }))
    }

    fn prove(
        &self,
        call: RustcSelectedCall,
        range: Option<std::ops::Range<usize>>,
        batch: Option<Result<RustcMappedProjection, &'static str>>,
    ) -> Result<RustcCallRangeObservation, &'static str> {
        let range = range.ok_or("rustc_call_range_unavailable")?;
        let (lines, bytes, digest) = rustc_mapped_parameter_range(
            self.observed.argv(),
            self.observed.segment_ends(),
            self.parameter,
            call.call[0],
            range.clone(),
            call.extern_branch.is_some(),
        )?;
        let batch = batch.unwrap_or(Err("rustc_mapped_batch_missing"));
        let (projection_report, contributors, extern_roles) = match batch.and_then(|batch| {
            match (batch, call.extern_branch) {
                (RustcMappedProjection::Dirname(batch), None) => {
                    let report = batch.report(lines.len(), bytes, digest)?;
                    Ok((report, Ok(batch.into_group_stream()), None))
                }
                (RustcMappedProjection::Extern(batch), Some(branch)) => {
                    let providers = batch.check(lines.len(), bytes, digest)?;
                    let members = batch.roles.counts.iter().copied().map(u64::from).sum::<u64>();
                    let report = serde_json::json!({
                        "status": "observed",
                        "scope": "slug_local_declared_extern_inputs",
                        "branch": branch.label(),
                        "contributors": members,
                        "words": lines.len(),
                        "provider_use_sha256": hex::encode(providers),
                    });
                    Ok((report, Err("rustc_extern_has_no_dirname_stream"), Some(batch.roles)))
                }
                _ => Err("rustc_call_projection_mode"),
            }
        }) {
            Ok(projection) => projection,
            Err(reason) if call.cache_authority.is_some() => return Err(reason),
            Err(reason) => (
                serde_json::json!({"status": "refused", "reason": reason}),
                Err(reason),
                None,
            ),
        };
        let cache_role = call.cache_authority.map(|authority| {
            let (digest_key, extern_role) = if let Some(branch) = call.extern_branch {
                ("provider_use_sha256", Some((branch, extern_roles.as_ref().ok_or("rustc_extern_missing_input_roles")?)))
            } else {
                ("group_stream_digest", None)
            };
            let operand_digest = projection_report[digest_key].as_str()
                .ok_or("rustc_cache_operand_commitment")?;
            let commitment = VerifiedCacheMapperRole {
                declarations: self.declarations,
                authority: &authority,
                action: self.ordinal,
                call: call.call,
                range: &range,
                lines: &lines,
                parameter: self.parameter,
                range_digest: &digest,
                range_bytes: bytes,
                operand_digest,
                extern_role,
            }.finish().map_err(|_| "rustc_cache_frame_limit")?;
            let mut role = serde_json::json!({
                "input_role": "spawn_input",
                "owner_source_registration_sha256": hex::encode(authority),
                "sha256": hex::encode(commitment),
            });
            if let Some((_, selected)) = extern_role {
                role["input_role_counts"] = serde_json::json!(selected.counts);
                role["input_role_sha256"] = serde_json::json!(hex::encode(selected.sha256));
            }
            Ok::<_, &'static str>(role)
        }).transpose()?;
        let mut report = serde_json::json!({
            "status": "observed",
            "action": self.ordinal,
            "contributor_projection": projection_report,
            "output": 0,
            "coordinate": call.call,
            "argv_range": [range.start, range.end],
            "parameter_lines": [lines.start, lines.end],
            "parameter_path": self.parameter.path,
            "parameter_digest": self.parameter.digest,
            "argv_sha256": self.parameter.argv_sha256,
            "declarations_sha256": hex::encode(self.declarations),
            "range_digest": format!("{}/{bytes}", hex::encode(digest)),
        });
        if let Some(role) = cache_role {
            report["retained_cache_mapper"] = role;
        }
        Ok(RustcCallRangeObservation { report, contributors, logical_sha256: None })
    }
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
pub(in crate::runtime) struct CacheExternContributor<'a> {
    pub(in crate::runtime) alias: bool,
    pub(in crate::runtime) name: &'a str,
    pub(in crate::runtime) object: [u16; 2],
    pub(in crate::runtime) selected: [u16; 2],
    pub(in crate::runtime) role: u8,
    pub(in crate::runtime) group: u16,
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
pub(in crate::runtime) fn cache_extern_contributors_match<'a>(
    report: &serde_json::Value,
    count: usize,
    rows: impl IntoIterator<Item = CacheExternContributor<'a>>,
) -> bool {
    let projection = &report["contributor_projection"];
    let retained = &report["retained_cache_mapper"];
    let branch = match projection["branch"].as_str() {
        Some("objects") => 0,
        Some("metadata") => 1,
        _ => return false,
    };
    if count == 0 || count > 4096 || projection["contributors"].as_u64() != Some(count as u64) {
        return false;
    }
    let mut body = Sha256::new();
    body.update(b"slug-rustc-extern-selected-provider-v1\0");
    body.update([branch]);
    body.update((count as u16).to_be_bytes());
    let mut roles = rustc_contributors::InputRoleWriter::new();
    let mut seen = 0;
    for row in rows {
        seen += 1;
        if seen > count || row.name.is_empty() || row.name.len() > MAX_PATH_BYTES {
            return false;
        }
        let role = match row.role {
            0 => rustc_contributors::CrateInputRole::Output,
            1 if branch == 1 => rustc_contributors::CrateInputRole::MetadataCooutput,
            2 if branch == 1 => rustc_contributors::CrateInputRole::MetadataSibling,
            _ => return false,
        };
        body.update([u8::from(row.alias)]);
        body.update((row.name.len() as u16).to_be_bytes());
        body.update(row.name.as_bytes());
        body.update(row.group.to_be_bytes());
        roles.record(row.object, row.selected, role);
    }
    let roles = roles.finish();
    seen == count && projection["provider_use_sha256"].as_str() == Some(hex::encode(body.finalize()).as_str())
        && retained["input_role_sha256"].as_str() == Some(hex::encode(roles.sha256).as_str())
        && retained["input_role_counts"] == serde_json::json!(roles.counts)
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[test]
fn cache_extern_contributor_comparison_requires_exact_order_and_roles() {
    let a = [2, 1];
    let b = [4, 0];
    let mut body = Sha256::new();
    body.update(b"slug-rustc-extern-selected-provider-v1\0");
    body.update([1]);
    body.update(2u16.to_be_bytes());
    for (alias, name, group) in [(true, "a", 0u16), (false, "b", 1u16)] {
        body.update([u8::from(alias)]);
        body.update((name.len() as u16).to_be_bytes());
        body.update(name.as_bytes());
        body.update(group.to_be_bytes());
    }
    let mut roles = rustc_contributors::InputRoleWriter::new();
    roles.record(a, [2, 0], rustc_contributors::CrateInputRole::MetadataCooutput);
    roles.record(b, b, rustc_contributors::CrateInputRole::Output);
    let roles = roles.finish();
    let report = serde_json::json!({
        "contributor_projection": {"branch": "metadata", "contributors": 2, "provider_use_sha256": hex::encode(body.finalize())},
        "retained_cache_mapper": {"input_role_counts": roles.counts, "input_role_sha256": hex::encode(roles.sha256)},
    });
    let first = || CacheExternContributor { alias: true, name: "a", object: a, selected: [2, 0], role: 1, group: 0 };
    let second = || CacheExternContributor { alias: false, name: "b", object: b, selected: b, role: 0, group: 1 };
    assert!(cache_extern_contributors_match(&report, 2, [first(), second()]));
    assert!(!cache_extern_contributors_match(&report, 2, [second(), first()]));
    assert!(!cache_extern_contributors_match(&report, 2, [CacheExternContributor { selected: [3, 0], ..first() }, second()]));
    assert!(!cache_extern_contributors_match(&report, 2, [CacheExternContributor { alias: false, ..first() }, second()]));
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
struct VerifiedCacheMapperRole<'a> {
    declarations: &'a [u8; 32],
    authority: &'a [u8; 32],
    action: u32,
    call: [usize; 2],
    range: &'a std::ops::Range<usize>,
    lines: &'a std::ops::Range<usize>,
    parameter: &'a ForcedMultilineParamCommitment,
    range_digest: &'a [u8; 32],
    range_bytes: usize,
    operand_digest: &'a str,
    extern_role: Option<(rustc_extern::Branch, &'a rustc_contributors::InputRoleEvidence)>,
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
impl VerifiedCacheMapperRole<'_> {
    fn finish(&self) -> Result<[u8; 32], WitnessError> {
        let mut budget = WitnessBudget::new(24, 8192);
        let domain: &[u8] = if self.extern_role.is_some() { b"slug-rustc-cache-extern-spawn-input-v1" }
            else { b"slug-rustc-cache-dirname-spawn-input-v1" };
        let mut writer = WitnessWriter::new(&mut budget, domain)?;
        if let Some((branch, _)) = self.extern_role {
            writer.tag(branch as u8)?;
        }
        writer.bytes(self.declarations)?;
        writer.bytes(self.authority)?;
        for position in [
            self.action as usize,
            0, // The admitted primary output producer slot.
            self.call[0],
            self.call[1],
            self.range.start,
            self.range.end,
            self.lines.start,
            self.lines.end,
            self.range_bytes,
        ] {
            writer.count(position)?;
        }
        writer.text(&self.parameter.path)?;
        writer.text(&self.parameter.digest)?;
        writer.text(&self.parameter.argv_sha256)?;
        writer.bytes(self.range_digest)?;
        writer.text(self.operand_digest)?;
        if let Some((_, roles)) = self.extern_role {
            writer.bytes(&roles.sha256)?;
            for count in roles.counts {
                writer.count(count as usize)?;
            }
        }
        Ok(writer.finish())
    }
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
fn rustc_parameter_words<'a>(
    argv: &'a [String],
    ends: &[usize],
    parameter: &ForcedMultilineParamCommitment,
    segment: usize,
    range: std::ops::Range<usize>,
) -> Result<(std::ops::Range<usize>, &'a [String]), &'static str> {
    let begin = *ends.get(segment).ok_or("rustc_call_segment_bounds")?;
    let end = *ends
        .get(segment.checked_add(1).ok_or("rustc_call_segment_bounds")?)
        .ok_or("rustc_call_segment_bounds")?;
    if begin != parameter.argument
        || end.checked_sub(begin) != Some(parameter.lines)
        || range.start < begin
        || range.end > end
    {
        return Err("rustc_call_parameter_segment");
    }
    let words = argv.get(range.clone()).ok_or("rustc_call_argv_bounds")?;
    Ok((range.start - begin..range.end - begin, words))
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
fn rustc_source_root_word<'a>(
    argv: &'a [String],
    ends: &[usize],
    parameter: &ForcedMultilineParamCommitment,
    root: RustcSourceCrateRoot<'_>,
    range: std::ops::Range<usize>,
    declared: bool,
) -> Result<&'a str, &'static str> {
    if !declared {
        return Err("rustc_cache_crate_root_missing_declared_source");
    }
    let (lines, words) = rustc_parameter_words(argv, ends, parameter, root.call[0], range)?;
    let [word] = words else { return Err("rustc_source_root_range") };
    if root.call[1] != 0 || lines != (0..1) {
        return Err("rustc_source_root_range");
    }
    if word.is_empty() || word.len() > MAX_PATH_BYTES
        || word.bytes().any(|byte| matches!(byte, 0 | b'\r' | b'\n'))
    {
        return Err("rustc_source_root_word");
    }
    // Exact label membership was authenticated before rendering. Borrow the
    // canonical exec path components for the non-directory File branch.
    if !matches!(root.artifact, AnalysisArtifact::Source(label) if label == root.label) {
        return Err("rustc_source_root_registration");
    }
    let parts = root.artifact.path_parts();
    let mut suffix = word.as_str();
    for &part in parts.as_slice() {
        suffix = suffix.strip_prefix(part).ok_or("rustc_source_root_word")?;
    }
    if !suffix.is_empty() {
        return Err("rustc_source_root_word");
    }
    Ok(word)
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
fn rustc_mapped_parameter_range(
    argv: &[String],
    ends: &[usize],
    parameter: &ForcedMultilineParamCommitment,
    segment: usize,
    range: std::ops::Range<usize>,
    extern_word: bool,
) -> Result<(std::ops::Range<usize>, usize, [u8; 32]), &'static str> {
    const MAX_WORDS: usize = 4_096;
    const MAX_BYTES: usize = 1 << 20;
    let (lines, words) = rustc_parameter_words(argv, ends, parameter, segment, range)?;
    if words.is_empty() || words.len() > MAX_WORDS {
        return Err("rustc_call_word_bound");
    }
    let mut bytes = 0usize;
    let mut hash = Sha256::new();
    let prefix = if extern_word { "--extern=" } else { "-Ldependency=" };
    for word in words {
        bytes = bytes.checked_add(word.len() + 1)
            .filter(|&bytes| bytes <= MAX_BYTES)
            .ok_or("rustc_call_byte_bound")?;
        if !word.strip_prefix(prefix).is_some_and(|path| !path.is_empty())
            || word.bytes().any(|byte| matches!(byte, 0 | b'\r' | b'\n'))
        {
            return Err(if extern_word { "rustc_extern_word_format" } else { "rustc_call_dirname_format" });
        }
        hash.update(word.as_bytes());
        hash.update(b"\n");
    }
    Ok((lines, bytes, hash.finalize().into()))
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[test]
fn rustc_observed_call_ranges_keep_pair_coordinates_across_sorted_insertion() {
    let primary = [2, 19];
    let dirname = [2, 20];
    let mut calls = RustcObservedCalls::new(primary);
    assert_eq!(calls.as_slice(), &[primary]);
    calls.insert(dirname).unwrap();
    assert_eq!(calls.as_slice(), &[primary, dirname]);

    // Model range-only calls registered before and after the authority pair.
    let extra = SpawnSpec::MAX_OBSERVED_ARGS_CALLS - 3;
    calls.insert([3, 0]).unwrap();
    for slot in (0..extra).rev() {
        calls.insert([1, slot]).unwrap();
    }
    assert_eq!(calls.as_slice().len(), SpawnSpec::MAX_OBSERVED_ARGS_CALLS);
    assert!(calls.as_slice().is_sorted());
    assert_eq!(calls.insert(dirname), Err("duplicate_rustc_call_coordinate"));
    assert_eq!(calls.insert([4, 0]), Err("rustc_call_coordinate_limit"));

    let mut ranges: RustcObservedCallRanges = Default::default();
    ranges[extra] = Some(95..102);
    ranges[extra + 1] = Some(102..208);
    ranges[extra + 2] = Some(221..221);
    assert_eq!(calls.range(&ranges, primary), Some(95..102));
    assert_eq!(calls.range(&ranges, dirname), Some(102..208));
    assert_eq!(calls.range(&ranges, [3, 0]), Some(221..221));
    assert_eq!(calls.range(&ranges, [4, 0]), None);
    assert_eq!(calls.range(&ranges, [1, 0]), None);
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[test]
fn rustc_source_root_range_is_the_first_declared_parameter_word() {
    let label = CanonicalLabel::parse("@@//pkg:sub/lib.rs").unwrap();
    let artifact = AnalysisArtifact::Source(label.clone());
    let root = RustcSourceCrateRoot { label: &label, artifact: &artifact, registration: None, call: [1, 0] };
    let words = ["wrapper", "pkg/sub/lib.rs", "pkg/sub/lib.rs"].map(str::to_owned);
    let ends = [0, 1, 3];
    let parameter = ForcedMultilineParamCommitment {
        primary: "crate".into(), path: "crate-0.params".into(), argument: 1,
        digest: String::new(), lines: 2, argv_sha256: String::new(),
    };
    let check = |argv: &[String], range, declared| {
        rustc_source_root_word(argv, &ends, &parameter, root, range, declared).map(str::len)
    };
    assert_eq!(check(&words, 1..2, true), Ok("pkg/sub/lib.rs".len()));
    assert_eq!(check(&words, 1..2, false), Err("rustc_cache_crate_root_missing_declared_source"));
    assert_eq!(check(&words, 2..3, true), Err("rustc_source_root_range"));
    let mut foreign_path = words;
    foreign_path[1].push('x');
    assert_eq!(check(&foreign_path, 1..2, true), Err("rustc_source_root_word"));
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[test]
fn rustc_dirname_range_requires_the_observed_parameter_segment() {
    let words = [
        "wrapper", "-Ldependency=a", "--cfg=x", "-Ldependency=a", "-Ldependency=b", "-Ldependency=b",
    ].map(str::to_owned);
    let ends = [1, 2, 5, 6];
    let parameter = ForcedMultilineParamCommitment {
        primary: "rustc".into(),
        path: "rustc-0.params".into(),
        argument: 2,
        digest: String::new(),
        lines: 3,
        argv_sha256: String::new(),
    };
    let expected = b"-Ldependency=a\n-Ldependency=b\n";
    let digest: [u8; 32] = Sha256::digest(expected).into();
    assert_eq!(
        rustc_mapped_parameter_range(&words, &ends, &parameter, 1, 3..5, false),
        Ok((1..3, expected.len(), digest)),
    );
    let mut extern_words = words.clone();
    extern_words[3] = "--extern=a=k/liba.rlib".into();
    extern_words[4] = "--extern=b=k/libb.rmeta".into();
    let extern_bytes = b"--extern=a=k/liba.rlib\n--extern=b=k/libb.rmeta\n";
    let extern_digest: [u8; 32] = Sha256::digest(extern_bytes).into();
    assert_eq!(rustc_mapped_parameter_range(&extern_words, &ends, &parameter, 1, 3..5, true),
        Ok((1..3, extern_bytes.len(), extern_digest)));
    assert_eq!(rustc_mapped_parameter_range(&words, &ends, &parameter, 1, 3..5, true),
        Err("rustc_extern_word_format"));
    let mut role = VerifiedCacheMapperRole {
        declarations: &[1; 32],
        authority: &[2; 32],
        action: 4,
        call: [1, 2],
        range: &(3..5),
        lines: &(1..3),
        parameter: &parameter,
        range_digest: &digest,
        range_bytes: expected.len(),
        operand_digest: "group_stream_a",
        extern_role: None,
    };
    let matched = role.finish().unwrap();
    role.authority = &[3; 32];
    assert_ne!(role.finish().unwrap(), matched);
    role.authority = &[2; 32];
    role.operand_digest = "group_stream_b";
    assert_ne!(role.finish().unwrap(), matched);
    for (segment, range, reason) in [
        (0, 1..2, "rustc_call_parameter_segment"),
        (1, 4..6, "rustc_call_parameter_segment"),
        (1, 3..3, "rustc_call_word_bound"),
        (1, 2..3, "rustc_call_dirname_format"),
    ] {
        assert_eq!(
            rustc_mapped_parameter_range(&words, &ends, &parameter, segment, range, false),
            Err(reason),
        );
    }
}

#[derive(Default)]
enum RustcParameterProjection {
    #[default]
    Unseen,
    Refused(&'static str),
    Observed(
        ForcedMultilineParamCommitment,
        Option<RustcCrateRootProjection>,
    ),
}

#[derive(Debug, Eq, PartialEq)]
struct RustcCrateRootProjection {
    action: u32,
    producer: u32,
    output: u32,
    first_word: [u8; 32],
    word_bytes: usize,
}

impl RustcParameterProjection {
    fn observe(
        &mut self,
        spec: &SpawnSpec,
        argv: &[String],
        segment_ends: Option<&[usize]>,
        producers: &Producers<'_>,
    ) {
        *self = if !matches!(self, Self::Unseen) {
            Self::Refused("ambiguous_selected_rustc")
        } else if let Some(ends) = segment_ends {
            spec.observe_forced_multiline_param(argv, ends)
                .map(|parameter| {
                    let crate_root =
                        RustcCrateRootProjection::observe(spec, argv, ends, &parameter, producers);
                    Self::Observed(parameter, crate_root)
                })
                .unwrap_or(Self::Refused("forced_multiline_unavailable"))
        } else {
            Self::Refused("segment_offsets_unavailable")
        };
    }

    fn append_terminal(
        self,
        output: &mut String,
        declarations_sha256: &[u8; 32],
        action_count: usize,
    ) {
        let reason = match self {
            Self::Unseen => "selected_rustc_missing",
            Self::Refused(reason) => reason,
            Self::Observed(parameter, crate_root) => {
                // The producer admits only exec-relative ASCII path characters.
                writeln!(output, concat!(
                    r#"{{"slug_rustc_parameter_projection":{{"version":1,"primary":"{}","path":"{}","#,
                    r#""argument":{},"digest":"{}","lines":{},"argv_sha256":"{}"}}}}"#,
                ), parameter.primary, parameter.path, parameter.argument, parameter.digest,
                   parameter.lines, parameter.argv_sha256).unwrap();
                if let Some(crate_root) = crate_root {
                    writeln!(output, concat!(
                        r#"{{"slug_rustc_crate_root_projection":{{"version":1,"action_count":{},"action":{},"producer":{},"output":{},"#,
                        r#""argument":{},"param_digest":"{}","first_word_digest":"{}/{}","declarations_sha256":"{}"}}}}"#,
                    ), action_count, crate_root.action, crate_root.producer, crate_root.output, parameter.argument,
                       parameter.digest, hex::encode(crate_root.first_word), crate_root.word_bytes,
                       hex::encode(declarations_sha256)).unwrap();
                }
                return;
            }
        };
        writeln!(
            output,
            r#"{{"slug_rustc_parameter_coverage":{{"version":1,"reason":"{reason}"}}}}"#,
        )
        .unwrap();
    }
}

impl RustcCrateRootProjection {
    fn observe(
        spec: &SpawnSpec,
        argv: &[String],
        ends: &[usize],
        parameter: &ForcedMultilineParamCommitment,
        producers: &Producers<'_>,
    ) -> Option<Self> {
        // The parameter witness already proved there is exactly one spill.
        let args =
            spec.command_line()
                .segments()
                .iter()
                .zip(ends)
                .find_map(|(segment, start)| match segment {
                    RetainedCommandLineSegment::ArgsSnapshot(args)
                        if args.param_file().is_some() && *start == parameter.argument =>
                    {
                        Some(args)
                    }
                    _ => None,
                })?;
        let (root, code, _) = retained_rustc_crate_root(args.recipe().calls().first()?)?;
        if !pinned_rustc_crate_root_mapper(code) {
            return None;
        }
        let AnalysisArtifact::Derived { owner, .. } = root else {
            return None;
        };

        let primary = producers.get(&(owner.clone(), spec.outputs().first()?))?;
        if primary.slot != 0 || !std::ptr::eq(primary.declaration.spawn_spec()?, spec) {
            return None;
        }
        let mut declared = false;
        visit_declared_artifact_sources(spec.inputs(), |input| {
            declared |= input.artifact == Some(root)
        })
        .ok()?;
        if !declared {
            return None;
        }
        let word = argv.get(parameter.argument)?;
        let (producer, output) = rustc_crate_root_producer(producers, root, word)?;
        Some(Self {
            action: primary.ordinal,
            producer,
            output,
            first_word: Sha256::digest(word.as_bytes()).into(),
            word_bytes: word.len(),
        })
    }
}

fn retained_rustc_crate_root(
    call: &RetainedArgCall,
) -> Option<(&AnalysisArtifact, &slug_build_api_v2::CallableCode, Option<&str>)> {
    let RetainedArgCall::AddAll(first) = call else {
        return None;
    };
    let options = first.options();
    if options.arg_name.is_some()
        || options.format_each.is_some()
        || options.before_each.is_some()
        || options.join_with.is_some()
        || options.format_joined.is_some()
        || options.terminate_with.is_some()
        || options.uniquify
    {
        return None;
    }
    let RetainedVectorSource::Mapped {
        inputs: RetainedArgsInputs::Sequence(values),
        mapper,
        registration_location,
    } = first.source()
    else {
        return None;
    };
    let [value] = values.as_ref() else {
        return None;
    };
    let AnalysisValueKind::Tuple([file, root_path]) = value.kind() else {
        return None;
    };
    if !matches!(root_path.kind(), AnalysisValueKind::String("")) {
        return None;
    }
    let AnalysisValueKind::Artifact(root) = file.kind() else {
        return None;
    };
    let CallableNode::Function(function) = mapper.published_callable().node() else {
        return None;
    };
    Some((root, &function.code, registration_location.as_deref()))
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[derive(Clone, Copy)]
struct RustcSourceCrateRoot<'a> {
    label: &'a CanonicalLabel,
    artifact: &'a AnalysisArtifact,
    registration: Option<&'a str>,
    call: [usize; 2],
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
fn pinned_rustc_source_crate_root<'a>(
    spawn: &'a SpawnSpec,
    providers: &slug_build_api_v2::ProviderCollection,
) -> Option<RustcSourceCrateRoot<'a>> {
    use slug_build_api_v2::ProviderId;
    use slug_build_api_v2::RetainedParamFileFormat;

    let segments = spawn.command_line().segments();
    if segments.len() > 4096 {
        return None;
    }
    let mut parameterized = segments.iter().enumerate().filter_map(|(index, segment)| match segment {
        RetainedCommandLineSegment::ArgsSnapshot(snapshot) =>
            snapshot.param_file().map(|policy| (index, snapshot, policy)),
        RetainedCommandLineSegment::LiteralRun(_) => None,
    });
    let (segment, snapshot, policy) = parameterized.next()?;
    if parameterized.next().is_some()
        || policy.flag_format() != "@%s"
        || !policy.use_always()
        || snapshot.recipe().write_format() != RetainedParamFileFormat::Multiline
    {
        return None;
    }
    let (file, code, registration) = retained_rustc_crate_root(snapshot.recipe().calls().first()?)?;
    let AnalysisArtifact::Source(label) = file else {
        return None;
    };
    if code.source.data().reachable.len() > rustc_mapper::MAX_MAPPER_SOURCE_ROWS
        || !pinned_rustc_crate_root_mapper(code)
    {
        return None;
    }
    let id = ProviderId::new("@@rules_rust+//rust/private:providers.bzl", "CrateInfo").ok()?;
    let root = providers.user(&id)?.field("root")?;
    matches!(root.kind(), AnalysisValueKind::Artifact(AnalysisArtifact::Source(declared))
        if declared == label)
        .then_some(RustcSourceCrateRoot {
            label,
            artifact: file,
            registration,
            call: [segment, 0],
        })
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
fn cli_compile_data(
    providers: &slug_build_api_v2::ProviderCollection,
    work: &mut usize,
) -> Result<[AnalysisArtifact; 2], &'static str> {
    use slug_build_api_v2::AnalysisDepsetSuccessor;
    use slug_build_api_v2::DepsetOrder;
    use slug_build_api_v2::ProviderId;

    const INVALID: &str = "rustc_cli_compile_data";
    rustc_contributors::debit(work, providers.len())?;
    let id = ProviderId::new("@@rules_rust+//rust/private:providers.bzl", "CrateInfo")
        .map_err(|_| INVALID)?;
    let provider = providers.user(&id).ok_or(INVALID)?;
    rustc_contributors::debit(work, provider.fields().len())?;
    let AnalysisValueKind::Depset(files) = provider.field("compile_data").ok_or(INVALID)?.kind()
    else {
        return Err(INVALID);
    };
    // rust_binary publishes depset(compile_data) directly. The two pin files
    // are sources. Only the two binaries contribute extra Rustc producers.
    let slots = files.successors();
    if files.order() != DepsetOrder::Default || slots.len() != 4 {
        return Err(INVALID);
    }
    rustc_contributors::debit(work, slots.len())?;
    let mut binaries = [None, None];
    for slot in slots {
        let AnalysisDepsetSuccessor::Direct(value) = slot else {
            return Err(INVALID);
        };
        let AnalysisValueKind::Artifact(file) = value.kind() else {
            return Err(INVALID);
        };
        let (owner, output) = match file {
            AnalysisArtifact::Source(_) => continue,
            AnalysisArtifact::Derived { owner, output }
                if output.kind() == ActionOutputKind::File =>
            {
                (owner, output)
            }
            _ => return Err(INVALID),
        };
        let (index, label) = match output.root_relative_path() {
            "app/slug_repository_helper_v2/repository_helper_image" => (
                0,
                "@@//app/slug_repository_helper_v2:repository_helper_image",
            ),
            "app/slug_reapi_v2/worker/native_support_worker" => {
                (1, "@@//app/slug_reapi_v2/worker:native_support_worker")
            }
            _ => return Err(INVALID),
        };
        if owner.label() != &CanonicalLabel::parse(label).map_err(|_| INVALID)?
            || binaries[index].replace(file).is_some()
        {
            return Err(INVALID);
        }
    }
    let [Some(helper), Some(worker)] = binaries else {
        return Err(INVALID);
    };
    Ok([helper.clone(), worker.clone()])
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[test]
fn cli_compile_data_requires_the_exact_binary_inputs() {
    use slug_build_api_v2::AnalysisDepset;
    use slug_build_api_v2::AnalysisValue;
    use slug_build_api_v2::DepsetOrder;
    use slug_build_api_v2::ProviderCollection;
    use slug_build_api_v2::ProviderId;
    use slug_build_api_v2::ProviderIdentity;
    use slug_build_api_v2::ProviderOccurrence;
    use slug_build_api_v2::ProviderValue;

    let root = crate::runtime::configured_output::test_root();
    let binary = |label, path: &'static str, kind| AnalysisArtifact::Derived {
        owner: AnalysisConfiguredTargetKey::new(
            CanonicalLabel::parse(label).unwrap(),
            root.configuration().canonical_bytes(),
        ),
        output: ActionOutput::new(root.clone(), path, kind),
    };
    let helper_label = "@@//app/slug_repository_helper_v2:repository_helper_image";
    let helper_path = "app/slug_repository_helper_v2/repository_helper_image";
    let helper = binary(helper_label, helper_path, ActionOutputKind::File);
    let worker = binary(
        "@@//app/slug_reapi_v2/worker:native_support_worker",
        "app/slug_reapi_v2/worker/native_support_worker",
        ActionOutputKind::File,
    );
    let source = |label| AnalysisArtifact::Source(CanonicalLabel::parse(label).unwrap());
    let providers = |other| {
        let files = [
            source("@@//:admission"),
            worker.clone(),
            source("@@//:pin"),
            other,
        ];
        let data = AnalysisDepset::new(
            DepsetOrder::Default,
            files.into_iter().map(AnalysisValue::artifact).collect(),
            vec![],
        )
        .unwrap();
        let id = ProviderId::new("@@rules_rust+//rust/private:providers.bzl", "CrateInfo").unwrap();
        let provider = ProviderOccurrence::new(
            ProviderIdentity::user(id),
            [("compile_data", AnalysisValue::depset(data))],
        );
        ProviderCollection::from_values(vec![ProviderValue::Occurrence(provider)], false).unwrap()
    };
    let valid = providers(helper.clone());
    let mut work = 6;
    assert_eq!(
        cli_compile_data(&valid, &mut work).unwrap(),
        [helper, worker.clone()]
    );
    assert_eq!(work, 0);
    assert_eq!(
        cli_compile_data(&valid, &mut 5),
        Err("rustc_contributor_work_limit")
    );
    for invalid in [
        binary("@@//:other", helper_path, ActionOutputKind::File),
        binary(helper_label, "other", ActionOutputKind::File),
        binary(helper_label, helper_path, ActionOutputKind::Directory),
        worker.clone(),
        source("@@//:third"),
    ] {
        assert_eq!(
            cli_compile_data(&providers(invalid), &mut 6),
            Err("rustc_cli_compile_data")
        );
    }
}

fn pinned_rustc_crate_root_mapper(code: &slug_build_api_v2::CallableCode) -> bool {
    // DefP::signature_span covers the name through the last parameter.
    code.name == "_get_crate_root_path"
        && code.definition.start == 133_272
        && code.definition.end == 133_297
        && rustc_mapper::pinned_rustc_source(&code.source)
}

fn rustc_crate_root_producer(
    producers: &Producers<'_>,
    root: &AnalysisArtifact,
    word: &str,
) -> Option<(u32, u32)> {
    let AnalysisArtifact::Derived { owner, output } = root else {
        return None;
    };
    let producer = producers.get(&(owner.clone(), output))?;
    let link = admitted_artifact_symlink(producer.declaration)?;
    let SymlinkTarget::Artifact {
        input: AnalysisArtifact::Source(source),
        require_executable: false,
        use_exec_root_for_source: false,
    } = link.target()
    else {
        return None;
    };
    if source != &CanonicalLabel::parse("@@//app/slug_cli_v2:bootstrap_main.rs").ok()?
        || word.len() > MAX_PATH_BYTES
        || !word.is_ascii()
        || root.path() != word
    {
        return None;
    }
    Some((producer.ordinal, producer.slot))
}

/// Select exact action ordinals with one paid lookup per requested action
/// and per traversed owner range. Unselected actions are not read.
struct PendingActionRanges<'a, A> {
    start: u32,
    actions: &'a [A],
    next: u32,
}

impl<A> Default for PendingActionRanges<'_, A> {
    fn default() -> Self {
        Self { start: 0, actions: &[], next: 0 }
    }
}

impl<'a, A> PendingActionRanges<'a, A> {
    fn next(
        &mut self,
        pending: &PendingActions,
        owners: &mut impl Iterator<Item = &'a [A]>,
        work: &mut usize,
    ) -> Result<(u32, &'a A), GraphReceiptError> {
        const LIMIT: GraphReceiptError = GraphReceiptError::Limit(GraphReceiptLimit::Visits);
        const INVALID: GraphReceiptError =
            GraphReceiptError::Unsupported("unresolved pending action coordinate");
        let ordinal = pending
            .next_charged(self.next, work)
            .ok_or(if *work == 0 { LIMIT } else { INVALID })?;
        let mut end = self.start + self.actions.len() as u32;
        while ordinal >= end {
            *work = work.checked_sub(1).ok_or(LIMIT)?;
            self.start = end;
            self.actions = owners.next().ok_or(INVALID)?;
            let count = u32::try_from(self.actions.len()).map_err(|_| INVALID)?;
            end = end
                .checked_add(count)
                .filter(|&end| end as usize <= MAX_ACTIONS)
                .ok_or(INVALID)?;
        }
        *work = work.checked_sub(1).ok_or(LIMIT)?;
        self.next = ordinal + 1;
        Ok((ordinal, &self.actions[(ordinal - self.start) as usize]))
    }
}

fn write_pending_owner_frame(
    writer: &mut GraphReceiptWriter,
    scan: &mut usize,
    body: impl FnOnce(&mut GraphReceiptRecord<'_>) -> Result<(), GraphReceiptError>,
) -> Result<(), GraphReceiptError> {
    writer.record(2, |row| {
        row.charge_shape_visits(*scan)?;
        *scan = 0;
        body(row)
    })
}

#[test]
fn pending_action_ranges_charge_only_selected_actions_and_visited_owner_ranges() {
    const LIMIT: GraphReceiptError = GraphReceiptError::Limit(GraphReceiptLimit::Visits);
    let mut pending = PendingActions::default();
    pending.insert(63);
    pending.insert(130);
    assert!(!pending.ranges_within_full_scan(257, 2));
    assert!(pending.ranges_within_full_scan(258, 2));
    let before = [0; 63];
    let between = [0; 66];
    let tail = [0; 2048];
    let groups: [&[u8]; 6] = [&[], &before, &[1], &between, &[2], &tail];

    let mut cursor = PendingActionRanges::default();
    let mut owners = groups.into_iter();
    let mut exact = 5;
    assert_eq!(cursor.next(&pending, &mut owners, &mut exact), Ok((63, &1)));
    assert_eq!(exact, 0);
    let mut exact = 5;
    assert_eq!(cursor.next(&pending, &mut owners, &mut exact), Ok((130, &2)));
    assert_eq!(exact, 0);
    assert_eq!(owners.next().unwrap().as_ptr(), tail.as_ptr());

    let mut short = 4;
    assert_eq!(
        PendingActionRanges::default().next(&pending, &mut groups.into_iter(), &mut short),
        Err(LIMIT),
    );
    assert_eq!(short, 0);
}

#[test]
fn pending_owner_frames_pay_selection_even_on_refusal() {
    const CALLBACK: GraphReceiptError = GraphReceiptError::Unsupported("test callback refusal");
    let make_writer = |work, bytes| {
        let mut writer = GraphReceiptWriter::new(
            GraphReceiptVerb::Aquery,
            "aquery_completed_cpp_owner_v2",
            GraphReceiptLimits::new(2, work, bytes, 16),
        )?;
        writer.record(1, |row| row.charge_shape_visits(MAX_ACTIONS.div_ceil(64)))?;
        Ok::<_, GraphReceiptError>(writer)
    };
    let prefix = make_writer(256, 1024).unwrap();
    let prefix_work = prefix.visit_usage().0;
    assert_eq!(prefix_work, 129);

    for (body_result, expected) in [(Ok(()), 2), (Err(CALLBACK), 1)] {
        let mut writer = make_writer(prefix_work + 8, 1024).unwrap();
        let mut scan = 5;
        let result = write_pending_owner_frame(&mut writer, &mut scan, |row| {
            row.field(1, |value| value.u32(524))?;
            body_result
        });
        assert_eq!(result, body_result);
        assert_eq!(scan, 0);
        assert_eq!(writer.visit_usage().0, prefix_work + 8);
        assert_eq!(writer.row_usage().0, expected);
    }

    let mut writer = make_writer(prefix_work + 8, prefix.encoded_byte_usage().0).unwrap();
    let mut scan = 5;
    assert_eq!(
        write_pending_owner_frame(&mut writer, &mut scan, |_| panic!("frame did not open")),
        Err(GraphReceiptError::Limit(GraphReceiptLimit::Bytes)),
    );
    assert_eq!(writer.visit_usage().0 + scan, prefix_work + 6);
    assert_eq!(scan, 5);
}

/// Action ordinals awaiting extra typed evidence after the primary receipt.
struct PendingActions([u64; MAX_ACTIONS.div_ceil(64)]);

impl Default for PendingActions {
    fn default() -> Self {
        Self([0; MAX_ACTIONS.div_ceil(64)])
    }
}

impl PendingActions {
    fn ranges_within_full_scan(&self, actions: usize, selected: usize) -> bool {
        // One bitmap census, one sequential bitmap search plus at most one
        // overlapping word per selected row, and one visit per selected action.
        // Owner-range visits are bounded by the same owner count as the full scan.
        actions >= 2 * self.0.len() + selected
    }

    fn insert(&mut self, ordinal: u32) {
        let ordinal = ordinal as usize;
        self.0[ordinal / 64] |= 1 << (ordinal % 64);
    }

    fn remove(&mut self, ordinal: u32) {
        let ordinal = ordinal as usize;
        self.0[ordinal / 64] &= !(1 << (ordinal % 64));
    }

    fn contains(&self, ordinal: u32) -> bool {
        let ordinal = ordinal as usize;
        self.0[ordinal / 64] & (1 << (ordinal % 64)) != 0
    }

    fn ordinals(&self) -> impl Iterator<Item = usize> + '_ {
        self.0.iter().enumerate().flat_map(|(index, &word)| {
            let mut pending = word;
            std::iter::from_fn(move || {
                if pending == 0 {
                    return None;
                }
                let bit = pending.trailing_zeros() as usize;
                pending &= pending - 1;
                Some(index * 64 + bit)
            })
        })
    }

    fn first(&self) -> Option<u32> {
        self.0.iter().enumerate().find_map(|(index, word)| {
            (*word != 0).then(|| index as u32 * 64 + word.trailing_zeros())
        })
    }

    fn next_charged(&self, start: u32, work: &mut usize) -> Option<u32> {
        let first_word = start as usize / 64;
        for (index, &word) in self.0.iter().enumerate().skip(first_word) {
            *work = work.checked_sub(1)?;
            let word = if index == first_word {
                word & (u64::MAX << (start % 64))
            } else {
                word
            };
            if word != 0 {
                return Some(index as u32 * 64 + word.trailing_zeros());
            }
        }
        None
    }
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[derive(Default)]
struct CargoOperandCohort {
    attempted: usize,
    operands: usize,
    callbacks: usize,
    stopped: [usize; cargo_manifest_inputs::OPERAND_STAGES],
    // Action, stage, reason, initial visits/bytes, charged visits/bytes.
    first: Option<[usize; 7]>,
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
impl CargoOperandCohort {
    fn note(
        &mut self, action: u32, entry: (usize, usize), exit: (usize, usize),
        outcome: &cargo_manifest_inputs::CargoProofOutcome,
    ) {
        use cargo_manifest_inputs::CargoProofOutcome;

        self.attempted += 1;
        match outcome {
            CargoProofOutcome::Refused([stage, reason]) | CargoProofOutcome::Deferred([stage, reason]) => {
                self.stopped[*stage] += 1;
                self.first.get_or_insert([
                    action as usize, *stage, *reason,
                    entry.0, entry.1, entry.0 - exit.0, entry.1 - exit.1,
                ]);
            }
            CargoProofOutcome::Operand => self.operands += 1,
            CargoProofOutcome::Callback(..) => {
                self.operands += 1;
                self.callbacks += 1;
            }
        }
    }

    fn report(&self, authored: Option<&str>, omissions: &serde_json::Value, actions: usize) -> Option<serde_json::Value> {
        let mapped = &omissions["map_each_depset_only"];
        let family = mapped["by_family"][cargo_manifest_inputs::FAMILY].as_u64()?;
        let proofs = mapped["cargo"]["operand_proofs"].as_array()?;
        if self.attempted == 0 || self.attempted as u64 > family
            || proofs.len() != 2
            || proofs[0].as_u64() != Some(self.attempted as u64)
            || proofs[1].as_u64() != Some(self.operands as u64)
            || self.callbacks > self.operands
            || self.stopped.iter().sum::<usize>() != self.attempted.checked_sub(self.operands)?
            || self.first.is_some() != (self.attempted != self.operands)
            || self.first.is_some_and(|row| row[0] >= actions)
        {
            return None;
        }
        let row = serde_json::json!({
            "authored_sha256": authored?,
            "counts": [self.attempted, self.operands, self.callbacks],
            "stopped": self.stopped,
            "first": self.first,
        });
        (row.to_string().len() <= 256).then_some(row)
    }
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[test]
fn cargo_operand_cohort_reports_only_the_paid_ordinary_attempts() {
    use cargo_manifest_inputs::CargoProofOutcome;
    let mut cohort = CargoOperandCohort::default();
    let observations = serde_json::json!({"map_each_depset_only": {
        "by_family": {"CargoBuildScriptRun": 5},
        "cargo": {"operand_proofs": [3, 1]},
    }});
    let hash = "ba".repeat(32);
    cohort.note(1, (20, 256), (1, 256), &CargoProofOutcome::Refused([4, 1]));
    cohort.note(2, (20, 256), (0, 0), &CargoProofOutcome::Callback(
        cargo_manifest_inputs::Disposition::RootOccurrence, [1; 32],
    ));
    cohort.note(3, (20, 256), (0, 0), &CargoProofOutcome::Refused([5, 2]));
    let report = cohort.report(Some(&hash), &observations, 5).unwrap();
    assert_eq!(report["counts"], serde_json::json!([3, 1, 1]));
    assert_eq!(report["stopped"], serde_json::json!([0, 0, 0, 0, 1, 1]));
    assert_eq!(report["first"], serde_json::json!([1, 4, 1, 20, 256, 19, 0]));
    assert_eq!(report["authored_sha256"].as_str(), Some(hash.as_str()));
    assert!(cohort.report(None, &observations, 5).is_none());
    assert!(cohort.report(Some(&hash), &observations, 1).is_none());
    assert!(cohort.report(Some(&hash), &serde_json::Value::Null, 5).is_none());
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
pub(super) fn valid_cargo_normalized_admission(
    eligible: usize,
    settled: bool,
    before: (usize, usize),
    after: (usize, usize),
    counts: [usize; 3],
    legacy_provider_stops: usize,
) -> bool {
    let [attempted, operands, callbacks] = counts;
    let exhausted = |balance: (usize, usize)| balance.0 == 0 || balance.1 == 0;
    eligible <= legacy_provider_stops
        && callbacks <= operands && operands <= attempted && attempted <= eligible
        && after.0 <= before.0 && after.1 <= before.1
        && (settled || exhausted(before) && before == after)
        && (!exhausted(before) || before == after)
        && (eligible != 0 || before == after)
        && (attempted == 0 || settled && before.0 > after.0)
        && (operands == 0 || before.1 > after.1)
        && (attempted != 0 || before.1 == after.1)
        && (attempted != 0 || eligible == 0 || exhausted(before) || exhausted(after))
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[test]
fn cargo_normalized_suffix_requires_paid_eligibility_or_exhaustion() {
    let valid = |eligible, settled, before, after, counts| {
        valid_cargo_normalized_admission(eligible, settled, before, after, counts, 125)
    };
    assert!(valid(125, true, (100, 200), (90, 199), [1, 1, 1]));
    assert!(valid(125, true, (100, 200), (0, 200), [0; 3]));
    assert!(valid(125, false, (0, 200), (0, 200), [0; 3]));
    assert!(valid(0, true, (100, 200), (100, 200), [0; 3]));
    assert!(!valid(125, true, (100, 200), (99, 200), [0; 3]));
    assert!(!valid(125, true, (100, 200), (0, 199), [0; 3]));
    assert!(!valid(125, false, (100, 200), (0, 200), [0; 3]));
    assert!(!valid(0, true, (100, 200), (99, 200), [0; 3]));
    assert!(!valid(1, true, (100, 200), (95, 199), [2, 1, 1]));
    assert!(!valid(1, true, (100, 200), (95, 200), [1, 1, 1]));
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
struct TerminalWorkProbe {
    visits: usize,
    required: Option<[GraphReceiptDigest; 3]>,
    final_fields: Option<GraphReceiptDigest>,
    authored: Option<GraphReceiptDigest>,
    coverage: [usize; 6],
    whole_recipes: PendingActions,
    cargo_operands: PendingActions,
    cargo_callbacks: PendingActions,
    cpp_closed: PendingActions,
    mapper: Option<(u32, Option<[u32; 2]>)>,
    roots: Option<(usize, [u8; 32])>,
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
fn membership_comparison(before: &PendingActions, after: &PendingActions) -> [u32; 3] {
    before.0.iter().zip(&after.0).fold([0; 3], |[old, new, lost], (&a, &b)| {
        [old + a.count_ones(), new + b.count_ones(), lost + (a & !b).count_ones()]
    })
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[test]
fn expanded_aquery_membership_detects_replaced_completed_actions() {
    let mut before = PendingActions::default();
    before.insert(63);
    before.insert(64);
    let mut after = PendingActions::default();
    after.insert(63);
    after.insert(65);
    assert_eq!(membership_comparison(&before, &after), [2, 2, 1]);
    after.insert(64);
    assert_eq!(membership_comparison(&before, &after), [2, 3, 0]);
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[test]
fn expanded_aquery_preserves_exact_members_and_required_digest_snapshot() {
    let mut before = PendingActions::default();
    before.insert(63); before.insert(64);
    let mut after = PendingActions::default();
    after.insert(63); after.insert(65);
    assert_eq!(membership_comparison(&before, &after), [2, 2, 1]);
    after.insert(64);
    assert_eq!(membership_comparison(&before, &after), [2, 3, 0]);
    let mut writer = GraphReceiptWriter::new(GraphReceiptVerb::Aquery, "snapshot_test", GraphReceiptLimits::new(1, 32, 256, 4)).unwrap();
    writer.record(1, |row| row.field(1, |value| value.u32(7))).unwrap();
    let prefix = writer.current_digest().unwrap();
    let mut short = (0, 0);
    assert!(writer.try_supplement_within(2, &mut short, |row| row.field(1, |value| value.u32(8))).unwrap().is_err());
    assert_eq!(writer.current_digest().unwrap(), prefix);
    assert_eq!(writer.finish().unwrap(), prefix);
    assert_eq!(MAX_DECLARATION_ROWS, 2_000_000 / 3);
    assert_eq!(TERMINAL_VISITS, 8_000_000);
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
pub(super) struct CargoCallbackProbe {
    ordinal: u32,
    witness: Option<[u8; 32]>,
    pub(super) pass_entered: bool,
    operands: CargoOperandCohort,
    pub(super) before: Option<(usize, usize)>,
    pub(super) after: Option<(usize, usize)>,
    pub(super) phase: &'static str,
    pub(super) outcome: &'static str,
    pub(super) after_pass: Option<(usize, usize)>,
    pub(super) normalized_counts: [usize; 3],
    pub(super) normalized_admission: Option<(usize, bool, (usize, usize), (usize, usize))>,
    pub(super) cpp_completion_budget: Option<[[usize; 2]; 3]>,
    terminal_work: Option<TerminalWorkProbe>,
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
impl CargoCallbackProbe {
    pub(super) fn new(ordinal: u32) -> Self {
        Self {
            ordinal,
            witness: None,
            pass_entered: false,
            operands: CargoOperandCohort::default(),
            before: None,
            after: None,
            phase: "not_reached",
            outcome: "not_reached",
            after_pass: None,
            normalized_counts: [0; 3],
            normalized_admission: None,
            cpp_completion_budget: None,
            terminal_work: None,
        }
    }

    pub(super) fn observe_terminal_work(&mut self, expanded: bool) {
        self.terminal_work = Some(TerminalWorkProbe {
            visits: if expanded { TERMINAL_VISITS } else { MAX_VISITS },
            required: None,
            final_fields: None,
            authored: None,
            coverage: [0; 6],
            whole_recipes: PendingActions::default(),
            cargo_operands: PendingActions::default(),
            cargo_callbacks: PendingActions::default(),
            cpp_closed: PendingActions::default(),
            mapper: None,
            roots: None,
        });
    }

    pub(super) fn terminal_visit_limit(&self) -> usize {
        self.terminal_work.as_ref().map_or(TERMINAL_VISITS, |probe| probe.visits)
    }

    pub(super) fn compare_terminal_work(&self, expanded: &Self) -> Option<serde_json::Value> {
        let old = self.terminal_work.as_ref()?;
        let new = expanded.terminal_work.as_ref()?;
        let old_required = old.required?;
        let new_required = new.required?;
        old.final_fields?;
        new.final_fields?;
        let old_authored = old.authored?.sha256;
        let new_authored = new.authored?.sha256;
        if old.visits != MAX_VISITS || new.visits != TERMINAL_VISITS {
            return None;
        }
        let members = [
            membership_comparison(&old.whole_recipes, &new.whole_recipes),
            membership_comparison(&old.cargo_operands, &new.cargo_operands),
            membership_comparison(&old.cargo_callbacks, &new.cargo_callbacks),
            membership_comparison(&old.cpp_closed, &new.cpp_closed),
        ];
        let required_equal = old_required == new_required;
        let callback_equal = self.witness.is_some() && self.witness == expanded.witness;
        let mapper_preserved = old.mapper.is_none() || old.mapper == new.mapper;
        let roots_equal = old.roots.is_some_and(|(count, _)| count != 0) && old.roots == new.roots;
        let roots = [old.roots, new.roots].map(|value| value.map(|(count, digest)| (count, hex::encode(digest))));
        let recipe_conservation = old.coverage[0] + members[0][0] as usize == new.coverage[0] + members[0][1] as usize;
        let cpp_conservation = old.coverage[5] + members[3][0] as usize == new.coverage[5] + members[3][1] as usize;
        let fixed_coverage = old.coverage[1..5] == new.coverage[1..5];
        Some(serde_json::json!({
            "visits": [old.visits, new.visits],
            "required_equal": required_equal,
            "required_sha256": [old_required.map(|digest| hex::encode(digest.sha256)), new_required.map(|digest| hex::encode(digest.sha256))],
            "authored_sha256": [hex::encode(old_authored), hex::encode(new_authored)],
            "members": members,
            "coverage": [old.coverage, new.coverage],
            "callback_equal": callback_equal, "callback_sha256": [self.witness.map(hex::encode), expanded.witness.map(hex::encode)],
            "mapper_preserved": mapper_preserved,
            "mapper": [old.mapper, new.mapper],
            "roots_equal": roots_equal,
            "roots": roots,
            "recipe_conservation": recipe_conservation,
            "cpp_conservation": cpp_conservation,
            "fixed_coverage": fixed_coverage,
        }))
    }

    pub(super) fn operand_cohort(
        &self, authored: Option<&str>, omissions: &serde_json::Value, actions: usize,
    ) -> Option<serde_json::Value> {
        self.operands.report(authored, omissions, actions)
    }

    #[cfg(feature = "native-probe-observer")]
    fn canonical_owner_offer(&self) -> Option<(usize, usize)> {
        self.witness?;
        let (work, bytes) = self.after?;
        // Sample the selected action's available work at its tag-6 commit.
        // The later terminal check is read-only and has its own bounded meter.
        Some((work.min(32_768), bytes.min(20 << 20)))
    }

    #[cfg(feature = "native-probe-observer")]
    pub(super) fn canonical_owner_probe(
        &self,
        action: &ConfiguredAction,
        expected_callback: Option<(u32, [u8; 32])>,
    ) -> Option<(serde_json::Value, Option<serde_json::Value>, Option<serde_json::Value>)> {
        use slug_build_api_v2::analysis_value::owner_witness::{WitnessBudget, WitnessError};

        let (work, bytes) = self.canonical_owner_offer()?;
        if expected_callback != self.witness.map(|digest| (self.ordinal, digest)) {
            return None;
        }
        let mut budget = WitnessBudget::new(work, bytes);
        let (phase, result, callable_refusal, topology) =
            cargo_manifest_inputs::observe_committed_callback_owner(action, &mut budget);
        let (left_work, left_bytes) = budget.remaining();
        let status = match result {
            Ok(()) => "proved",
            Err(WitnessError::Limit) => "limit",
            Err(WitnessError::Unsupported) => "unsupported",
            Err(WitnessError::Invalid) => "invalid",
        };
        let callable_refusal = callable_refusal.map(|(slot, refusal)| {
            serde_json::json!([slot, refusal.component, refusal.available, refusal.requested])
        });
        let topology = topology.map(|probe| {
            let body = probe.body.map(|body| {
                serde_json::json!([body.members, body.first_unsupported, body.template_alias])
            });
            let result = serde_json::json!([
                self.ordinal, probe.topology, probe.default, probe.rows, body, probe.work,
            ]);
            assert!(result.to_string().len() <= 320, "bounded Cargo topology");
            result
        });
        Some((
            serde_json::json!([phase, status, work, bytes, left_work, left_bytes]),
            callable_refusal,
            topology,
        ))
    }
}

#[cfg(all(
    test,
    feature = "installed-cquery-diagnostic",
    feature = "native-probe-observer"
))]
#[test]
fn cargo_owner_probe_uses_the_selected_commit_balance_even_if_the_pass_drains() {
    let mut probe = CargoCallbackProbe::new(519);
    probe.after_pass = Some((0, 16 << 20));
    assert_eq!(probe.canonical_owner_offer(), None);
    probe.after = Some((23_791, 16_724_589));
    assert_eq!(probe.canonical_owner_offer(), None);
    probe.witness = Some([1; 32]);
    assert_eq!(probe.canonical_owner_offer(), probe.after);
    assert_eq!(probe.after_pass, Some((0, 16 << 20)));

    probe.after = Some((2_000_000, 64 << 20));
    assert_eq!(probe.canonical_owner_offer(), Some((32_768, 20 << 20)));
}

fn write_cargo_operands(
    evaluation: &BuildCommandEvaluation,
    candidates: &mut PendingActions,
    producers: &Producers<'_>,
    authored: &mut GraphReceiptWriter,
    remaining: &mut (usize, usize),
    samples: &mut OmissionSamples,
    pass: cargo_manifest_inputs::CargoOperandPass,
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))] mut cargo_probe: Option<
        &mut CargoCallbackProbe,
    >,
) -> Result<(usize, bool), GraphReceiptError> {
    use cargo_manifest_inputs::{CargoOperandPass, CargoProofOutcome};
    let mut deferred = 0;
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    if pass == CargoOperandPass::Legacy && let Some(probe) = cargo_probe.as_deref_mut() {
        probe.pass_entered = true;
    }
    if pass == CargoOperandPass::Legacy && candidates.first().is_none() {
        return Ok((0, true));
    }
    let mut ordinal = candidates.next_charged(0, &mut remaining.0);
    let mut start = 0;
    for owner in evaluation.analyses() {
        if ordinal.is_none() || remaining.0 == 0 || remaining.1 == 0 {
            break;
        }
        remaining.0 -= 1;
        let actions = owner.actions();
        let end = start + u32::try_from(actions.len()).expect("bounded declarations");
        while let Some(action) = ordinal.filter(|&action| action < end) {
            if remaining.0 == 0 || remaining.1 == 0 {
                return Ok((deferred, false));
            }
            remaining.0 -= 1;
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            let mut probe = cargo_probe
                .as_deref_mut()
                .filter(|probe| probe.ordinal == action);
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            let mut phase = "cargo_tag5_operand";
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            if let Some(probe) = probe.as_deref_mut() {
                probe.before = Some(*remaining);
            }
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            let entry = *remaining;
            let outcome = cargo_manifest_inputs::try_write_operand_with_callback(
                authored,
                remaining,
                &actions[(action - start) as usize],
                action,
                producers,
                pass,
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                &mut phase,
            );
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            if let Some(probe) = probe {
                use cargo_manifest_inputs::CargoProofOutcome;
                use cargo_manifest_inputs::Disposition;

                probe.after = Some(*remaining);
                probe.phase = phase;
                probe.outcome = match &outcome {
                    Ok(CargoProofOutcome::Callback(Disposition::ChildOccurrence, witness)) => {
                        probe.witness = Some(*witness);
                        "committed"
                    }
                    Ok(CargoProofOutcome::Callback(..)) => "wrong_input_route",
                    Ok(CargoProofOutcome::Operand) => "operand_only",
                    Ok(CargoProofOutcome::Refused(..) | CargoProofOutcome::Deferred(..)) => "operand_refused",
                    Err(_) => "receipt_error",
                };
            }
            let outcome = outcome?;
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            if let Some(probe) = cargo_probe.as_deref_mut() {
                if let Some(work) = probe.terminal_work.as_mut() {
                    if matches!(&outcome, CargoProofOutcome::Operand | CargoProofOutcome::Callback(..)) {
                        work.cargo_operands.insert(action);
                    }
                    if matches!(&outcome, CargoProofOutcome::Callback(..)) {
                        work.cargo_callbacks.insert(action);
                    }
                }
                if pass == CargoOperandPass::Legacy {
                    probe.operands.note(action, entry, *remaining, &outcome);
                } else {
                    probe.normalized_counts[0] += 1;
                    probe.normalized_counts[1] += usize::from(matches!(&outcome, CargoProofOutcome::Operand | CargoProofOutcome::Callback(..)));
                    probe.normalized_counts[2] += usize::from(matches!(&outcome, CargoProofOutcome::Callback(..)));
                }
            }
            let retry = pass == CargoOperandPass::Legacy && matches!(&outcome, CargoProofOutcome::Deferred(..));
            if retry {
                deferred += 1;
            } else {
                candidates.remove(action);
            }
            samples.account_cargo_attempt(outcome, pass);
            ordinal = candidates.next_charged(action + 1, &mut remaining.0);
        }
        start = end;
    }
    // If any legacy traversal cost stopped the pass, its unvisited bits
    // cannot become retry authority and no ordinary allowance was released.
    Ok((deferred, remaining.0 != 0 && remaining.1 != 0))
}

impl ActionFields<'_> {
    fn record(
        &mut self,
        write: impl FnOnce(
            &mut GraphReceiptWriter,
            u32,
            &mut FieldCoverage,
        ) -> Result<(), GraphReceiptError>,
    ) {
        let ordinal = self.ordinal;
        self.ordinal += 1;
        if let Some(writer) = &mut self.writer
            && let Err(error) = write(writer, ordinal, &mut self.coverage)
        {
            self.coverage.samples.note(
                Omission::FieldRefusal,
                Some(ordinal),
                refusal_reason(error),
            );
            self.writer = None;
        }
    }

    pub(super) fn spawn_segment_ends(
        &self,
        spec: &SpawnSpec,
        selected_rustc: bool,
        selected_cache: bool,
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))] observe_call: bool,
    ) -> Option<Vec<usize>> {
        const MAX_OFFSETS: usize = 4096;
        #[cfg(not(all(test, feature = "installed-cquery-diagnostic")))]
        let observe_call = false;
        if self.writer.is_none()
            && !observe_call
            && !(selected_rustc && matches!(self.rustc_parameter, RustcParameterProjection::Unseen))
            && !(selected_cache && matches!(self.cache_rustc, cache_rustc::Projection::Unseen))
        {
            return None;
        }
        let count = spec.command_line().segments().len().checked_add(1)?;
        if count > MAX_OFFSETS {
            return None;
        }
        let mut ends = Vec::new();
        ends.try_reserve_exact(count).ok()?;
        Some(ends)
    }

    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(super) fn rustc_wrapper_file(&mut self, file: &AnalysisArtifact) {
        if let Some(probe) = &mut self.rustc_wrapper {
            probe.visit(file, &self.producers);
        }
    }

    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(super) fn capture_rustc_wrapper(
        &mut self,
        action: &ConfiguredAction,
        observed: Option<&ObservedSpawnArguments<'_>>,
        ranges: RustcObservedCallRanges,
    ) {
        if let Some(probe) = &mut self.rustc_wrapper {
            probe.capture(action, self.ordinal, &self.producers, observed, ranges);
        }
    }

    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(super) fn rustc_mapped_batch(
        &mut self,
        coordinate: [usize; 2],
        inputs: &[slug_build_api_v2::AnalysisValue],
        mapped: &[CompactString],
    ) {
        if let Some(probe) = &mut self.rustc_call_range {
            let (slot, call) = if coordinate == probe.request.primary.call {
                (0, probe.request.primary)
            } else if let Some(call) = probe.request.paired_dirname.filter(|call| coordinate == call.call) {
                (1, call)
            } else {
                return;
            };
            let batch = &mut probe.mapped_batches[slot];
            *batch = Some(if batch.is_none() {
                match (&mut probe.cache_inputs, call.extern_branch) {
                    (Some(Err(reason)), _) => Err(*reason),
                    (Some(Ok(roles)), Some(branch)) => rustc_extern::observe(branch, inputs, mapped,
                        &self.producers, roles).map(RustcMappedProjection::Extern),
                    (Some(Ok(roles)), None) => rustc_contributors::observe(inputs, mapped,
                        &self.producers, Some(roles)).map(RustcMappedProjection::Dirname),
                    (None, None) => rustc_contributors::observe(inputs, mapped, &self.producers, None)
                        .map(RustcMappedProjection::Dirname),
                    (None, Some(_)) => Err("rustc_extern_missing_input_roles"),
                }
            } else {
                Err("duplicate_rustc_mapped_batch")
            });
        }
    }

    pub(super) fn observe_cache_rustc(
        &mut self,
        spec: &SpawnSpec,
        argv: &[String],
        observed: Option<&ObservedSpawnArguments<'_>>,
    ) {
        self.cache_rustc.observe(
            self.ordinal, spec, argv, observed.map(ObservedSpawnArguments::segment_ends),
        );
    }

    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(super) fn wants_rustc_family(&self) -> bool {
        self.family_command.as_ref().is_some_and(|observer|observer.borrow().wants_rustc_family(self.ordinal))
    }

    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(super) fn prepare_family_rustc<'a>(
        &self,
        action: &'a ConfiguredAction,
        providers: &slug_build_api_v2::ProviderCollection,
    ) -> Option<Result<rustc_wrapper::FamilyProbe<'a>, &'static str>> {
        let request = self
            .family_command
            .as_ref()?
            .borrow_mut()
            .reserve_ordered_rustc(self.ordinal)?;
        Some(rustc_wrapper::FamilyProbe::prepare(action, providers, request))
    }

    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(super) fn observe_family_spawn(
        &mut self,
        action: &ConfiguredAction,
        argv: &[String],
        observed: Option<&ObservedSpawnArguments<'_>>,
        ordered: Option<Result<rustc_wrapper::FamilyProbe<'_>, &'static str>>,
        ranges: &RustcObservedCallRanges,
    ) {
        if let Some(observer) = self.family_command.as_ref() {
            let mut rustc = observer.borrow_mut();
            if rustc.wants_rustc_family(self.ordinal) {
                let mut plan = rustc.admit_rustc_roles(self.ordinal, action, argv);
                let wants_script = ordered
                    .as_ref()
                    .is_some_and(|probe| probe.as_ref().is_ok_and(|probe| probe.is_bootstrap()));
                let (roles, script) = if plan.wrapper || plan.primary || plan.compiler.is_some() {
                    self.family_rustc_roles(action, observed, &mut plan, wants_script)
                } else {
                    (Vec::new(), None)
                };
                let paths = ordered.filter(|_| plan.ordered).map(|probe| {
                    probe?.capture(
                        self.ordinal,
                        action,
                        observed,
                        ranges,
                        &self.family_declarations,
                        &self.producers,
                        script,
                    )
                });
                rustc.rustc_family(self.ordinal, argv, &roles, plan, paths);
                return;
            }
            drop(rustc);
            let coordinate = |artifact: &AnalysisArtifact| {
                declared_artifact_coordinate(&self.producers, artifact)
            };
            let authority = cargo_manifest_inputs::pinned_command_authority(
                action,
                self.ordinal,
                argv,
                &coordinate,
            );
            observer
                .borrow_mut()
                .spawn(self.ordinal, action, argv, &coordinate, authority);
        }
    }

    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    fn family_rustc_roles<'a>(
        &'a self,
        action: &'a ConfiguredAction,
        observed: Option<&ObservedSpawnArguments<'_>>,
        plan: &mut FamilyRustcRolePlan,
        wants_script: bool,
    ) -> (Vec<FamilyRustcRole<'a>>, Option<rustc_wrapper::ArtifactSlot<'a>>) {
        use slug_build_api_v2::{RetainedSpawnInvocation, SpawnExecutable};
        let Some(spawn)=action.spawn_spec() else {return Default::default()};
        let Some(observed)=observed.filter(|row|row.execution_directories_for(spawn)) else {return Default::default()};
        let Some(primary)=action.outputs().first() else {return Default::default()};
        let Some(declaration)=self.producers.get(&(action.context().owner().artifact_owner(),primary)) else {return Default::default()};
        if !std::ptr::eq(declaration.declaration,action) || declaration.ordinal!=self.ordinal || declaration.slot!=0 || primary.kind()!=ActionOutputKind::File {return Default::default();}
        let mut rows=Vec::new();
        if rows.try_reserve_exact(8).is_err() || rows.capacity()!=8 {return (rows, None);}
        let executable=match spawn.invocation() {
            RetainedSpawnInvocation::Executable(SpawnExecutable::Artifact(file))=>Some(file),
            RetainedSpawnInvocation::Executable(SpawnExecutable::FilesToRun(run))=>run.executable(),
            _=>None,
        };
        // A bootstrap script has no wrapper-flags segment. Only the typed
        // script and selected compiler together can authorize that layout.
        let bootstrap = matches!(observed.segment_ends(), [1, 3, _])
            && observed.argv().get(1).is_some_and(|word| word == "--");
        if !bootstrap && plan.wrapper && let Some(file)=executable && let Ok((slot,_))=rustc_wrapper::ArtifactSlot::resolve(&self.producers,file)
            && observed.argv().first().map(String::as_str)==Some(slot.output.path()) {
            rows.push(FamilyRustcRole{position:0,role:"wrapper",producer:slot.producer as u32,output:slot.output});
        }
        let route = if bootstrap {
            executable.filter(|_| plan.wrapper && (!plan.ordered || wants_script))
                .map(rustc_sysroot::CompilerLaunch::Bootstrap)
        } else {
            observed.segment_ends().get(2).copied().map(rustc_sysroot::CompilerLaunch::Wrapped)
        };
        let script = if let Some([admit, launch]) = &mut plan.compiler
            && let Some(route) = route
            && let Ok(donor) = rustc_sysroot::SysrootDonor::admit_with_work(action, admit)
            && let Ok((coordinate, position, output, script)) =
                donor.compiler_word_with_work(action, observed, &self.producers, route, launch)
        {
            rows.push(FamilyRustcRole{position,role:"compiler",producer:u32::from(coordinate[0]),output});
            script
        } else if bootstrap {
            return (rows, None);
        } else {
            None
        };
        if plan.primary && let Ok(primary_roles)=rustc_wrapper::family_primary_output_words(action,observed,primary,bootstrap) {
            for (position,role) in primary_roles { rows.push(FamilyRustcRole{position,role,producer:self.ordinal,output:primary}); }
        }
        (rows, script)
    }

    pub(super) fn spawn(
        &mut self,
        spec: &SpawnSpec,
        argv: &[String],
        observed: Option<&ObservedSpawnArguments<'_>>,
        min_param_file_size: Option<i32>,
        selected_rustc: bool,
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))] call_range: Option<(
            &ConfiguredAction,
            RustcObservedCallRanges,
        )>,
    ) {
        let argv = observed.map_or(argv, ObservedSpawnArguments::argv);
        let segment_ends = observed.map(ObservedSpawnArguments::segment_ends);
        if selected_rustc {
            self.rustc_parameter
                .observe(spec, argv, segment_ends, &self.producers);
        }
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        if let Some((action, ranges)) = call_range
            && let Some(probe) = &mut self.rustc_call_range
        {
            probe.capture(
                action,
                self.ordinal,
                &self.producers,
                observed.filter(|value| value.execution_directories_for(spec)),
                ranges,
                &self.rustc_parameter,
            );
        }
        self.record(|writer, ordinal, coverage| {
            let resource = spec
                .resource_set()
                .map(|set| coverage.resource_witnesses.capture(set));
            let missing = write_spawn_fields(
                writer,
                ordinal,
                spec,
                argv,
                segment_ends,
                min_param_file_size,
                resource.as_ref().and_then(|result| result.as_ref().ok()),
                || {
                    // Configured execution resolves this option even when forced.
                    min_param_file_size?;
                    observed?.forced_param_placement(spec)
                },
            )?;
            let incomplete = [
                (missing.args_segment_boundaries, "segment_offsets"),
                (missing.conditional_threshold, "conditional_threshold"),
                (
                    missing.parameter_materialization,
                    "parameter_materialization",
                ),
                (missing.unused_inputs_artifact, "unused_inputs_artifact"),
            ]
            .into_iter()
            .find_map(|(missing, reason)| missing.then_some(reason));
            if let Some(reason) = incomplete {
                coverage.spawn_recipe += 1;
                coverage
                    .samples
                    .note(Omission::SpawnRecipe, Some(ordinal), reason);
            } else if missing.has_authored_args {
                coverage.spawn_recipe += 1;
                coverage.pending_authored.insert(ordinal);
            }
            if missing.inherited_values {
                coverage.inherited += 1;
                coverage
                    .samples
                    .note(Omission::Inherited, Some(ordinal), "inherited_values");
            }
            if missing.resource_set_value {
                coverage.resources += 1;
                coverage.samples.note(
                    Omission::Resources,
                    Some(ordinal),
                    resource
                        .and_then(Result::err)
                        .unwrap_or("resource_set_callback"),
                );
            }
            Ok(())
        });
    }

    pub(super) fn cpp_compile(
        &mut self,
        view: ConfiguredCppCompileActionView<'_>,
        options: &[CompactString],
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))] origins: Option<&[CppWordOrigin]>,
    ) {
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        if let Some(observer) = self.family_command.as_ref() {
            let coordinate=|artifact:&AnalysisArtifact| declared_artifact_coordinate(&self.producers,artifact);
            observer.borrow_mut().cpp(self.ordinal,view,options,origins,&coordinate);
        }
        let producers = self.producers.clone();
        let mut cpp_values = self.cpp_values.take();
        self.record(|writer, ordinal, coverage| {
            let action = view.action();
            let owner = view.owner().artifact_owner();
            if !action.outputs().first().is_some_and(|output| {
                producers.get(&(owner, output)).is_some_and(|producer| {
                    producer.ordinal == ordinal
                        && producer.slot == 0
                        && std::ptr::eq(producer.declaration, action)
                })
            }) {
                return Err(GraphReceiptError::Unsupported(
                    "unbound C++ fragment declaration",
                ));
            }
            if cpp_values.is_none() {
                cpp_values = Some(cpp_values::CppValues::new()?);
            }
            let CppCompileData {
                construction:
                    CppCompileConstruction {
                        // The joined declaration row encodes these values.
                        source: _,
                        outputs: _,
                        feature_configuration: _,
                        toolchain_cpp,
                        action_name,
                        mandatory_spawn_inputs,
                        cache_key_inputs,
                        declared_headers,
                        builtin_inputs,
                        additional_prunable_inputs,
                        environment,
                        execution_requirements,
                        selected_tool,
                        builtin_include_directories,
                        use_pic,
                        needs_include_validation,
                    },
                variables,
                compilation_context,
            } = view.data();
            let context = view.context();
            let platform = context.platform_fact().expect("checked effective platform");
            let cpp_values = cpp_values.as_mut().expect("admitted C++ values");
            writer.record(9, |row| {
                row.field(1, |value| value.u32(ordinal))?;
                row.field(2, |value| value.text(action_name))?;
                row.field(3, |value| {
                    value.sequence(options.len() + 1, |args| {
                        args.item(|value| value.text(selected_tool))?;
                        for option in options {
                            args.item(|value| value.text(option))?;
                        }
                        Ok(())
                    })
                })?;
                row.field(4, |value| pairs(value, environment.declared_fixed()))?;
                row.field(5, |value| pairs(value, environment.fixed().iter()))?;
                row.field(6, |value| texts(value, environment.inherited().iter()))?;
                row.field(7, |value| pairs(value, execution_requirements.iter()))?;
                // The renderer takes C++ requirements over platform properties
                // on equal keys. Retain both inputs to that exact merge.
                row.field(8, |value| {
                    pairs(
                        value,
                        platform
                            .exec_properties
                            .iter()
                            .map(|(k, v)| (k.as_str(), v.as_str())),
                    )
                })?;
                row.field(9, |value| {
                    texts(
                        value,
                        builtin_include_directories.iter().map(|p| p.as_str()),
                    )
                })?;
                row.field(10, |value| value.boolean(*use_pic))?;
                row.field(11, |value| value.boolean(*needs_include_validation))?;
                row.field(12, |value| {
                    cpp_values.write(
                        value,
                        variables,
                        compilation_context,
                        [
                            mandatory_spawn_inputs,
                            cache_key_inputs,
                            declared_headers,
                            builtin_inputs,
                            additional_prunable_inputs,
                        ],
                        Some((ordinal, toolchain_cpp)),
                    )
                })?;
                // The declaration's artifact-owner projection does not carry
                // these two configured target identity bits.
                row.field(13, |value| {
                    value.bytes(&[
                        u8::from(context.owner().should_apply_rule_transition()),
                        u8::from(view.execution_platform().should_apply_rule_transition()),
                    ])
                })
            })?;
            for site in cpp_values.take_omission_sites() {
                coverage.samples.note_cpp(ordinal, site);
            }
            // A valid row commits the scalar recipe and input-role declarations.
            // The descriptor proof covers every definition referenced by the row.
            if let Some(reason) = cpp_values.recipe_omission() {
                coverage.other += 1;
                coverage.samples.cpp_owner.primary += 1;
                coverage
                    .samples
                    .note(Omission::Other, Some(ordinal), reason);
            } else if cpp_values::additional_owner_context(context) {
                coverage.other += 1;
                coverage.samples.cpp_owner.queued += 1;
                coverage.pending_cpp_owner.insert(ordinal);
            }
            if environment.inherited().iter().len() != 0 {
                coverage.inherited += 1;
                coverage
                    .samples
                    .note(Omission::Inherited, Some(ordinal), "inherited_values");
            }
            Ok(())
        });
        self.cpp_values = cpp_values;
    }

    pub(super) fn file(&mut self, fields: FileActionFields<'_>) {
        let mut layout = std::mem::take(&mut self.manifest_layout);
        let producers = self.producers.clone();
        let coordinate =
            |artifact: &AnalysisArtifact| declared_artifact_coordinate(&producers, artifact);
        self.record(|writer, ordinal, coverage| {
            let result =
                write_file_action_fields(writer, ordinal, fields, &mut layout, &coordinate);
            if let Some(reason) = layout.take_refusal() {
                coverage
                    .samples
                    .note(Omission::FieldRefusal, Some(ordinal), reason);
            }
            match result? {
                Some(FileActionOmission::ManifestContents) => {
                    coverage.manifests += 1;
                    coverage.samples.note(
                        Omission::Manifests,
                        Some(ordinal),
                        "manifest_bytes_absent",
                    );
                }
                Some(FileActionOmission::BuildInfoCallback) => {
                    coverage.callbacks += 1;
                    coverage.samples.note(
                        Omission::Callbacks,
                        Some(ordinal),
                        "build_info_callback",
                    );
                }
                Some(FileActionOmission::SymlinkTreeInheritedEnvironment) => {
                    coverage.inherited += 1;
                    coverage
                        .samples
                        .note(Omission::Inherited, Some(ordinal), "inherited_values");
                }
                Some(FileActionOmission::RunfilesTree {
                    layout_unprojected,
                    inherits_launch_values,
                }) => {
                    if layout_unprojected {
                        coverage.other += 1;
                        coverage.samples.note(
                            Omission::Other,
                            Some(ordinal),
                            "runfiles_source_manifest_layout_link",
                        );
                    }
                    if inherits_launch_values {
                        coverage.inherited += 1;
                        coverage.samples.note(
                            Omission::Inherited,
                            Some(ordinal),
                            "inherited_values",
                        );
                    }
                }
                None => {}
            }
            Ok(())
        });
        self.manifest_layout = layout;
    }

    fn finish(
        mut self,
        expected_actions: usize,
    ) -> (
        Option<GraphReceiptWriter>,
        FieldCoverage,
        RustcParameterProjection,
    ) {
        let complete = self.ordinal as usize == expected_actions;
        let rustc_parameter = if complete {
            self.rustc_parameter
        } else {
            RustcParameterProjection::Refused("action_count_mismatch")
        };
        let writer = self.writer.and_then(|writer| {
            if !complete {
                self.coverage
                    .samples
                    .note(Omission::FieldRefusal, None, "action_count_mismatch");
                return None;
            }
            match writer.finished_usage() {
                Ok(_) => Some(writer),
                Err(error) => {
                    self.coverage
                        .samples
                        .note(Omission::FieldRefusal, None, refusal_reason(error));
                    None
                }
            }
        });
        match writer {
            Some(writer) => {
                if self.coverage.pending_cpp_owner.first().is_some() {
                    self.coverage.cpp_owner_values = self.cpp_values;
                }
                (Some(writer), self.coverage, rustc_parameter)
            }
            None => {
                let mut coverage = FieldCoverage {
                    other: expected_actions,
                    ..Default::default()
                };
                let index = Omission::FieldRefusal as usize;
                coverage.samples.rows[index] = self.coverage.samples.rows[index];
                (None, coverage, rustc_parameter)
            }
        }
    }
}

fn member_refusal(
    writer: &GraphReceiptWriter,
    action: usize,
    members: usize,
    cause: GraphReceiptError,
) -> anyhow::Error {
    let (rows, rows_limit) = writer.row_usage();
    let (visits, visits_limit) = writer.visit_usage();
    let (bytes, bytes_limit) = writer.encoded_byte_usage();
    anyhow::Error::new(cause).context(format!(
        "aquery receipt aquery_declarations: {cause} (member row action {action}, members \
         {members}, writer rows {rows}/{rows_limit}, visits {visits}/{visits_limit}, \
         bytes {bytes}/{bytes_limit})",
    ))
}

pub(super) fn declarations(
    evaluation: &BuildCommandEvaluation,
) -> anyhow::Result<AqueryDeclarationReceipt<'_>> {
    declarations_inner(
        evaluation,
        None,
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        None,
    )
}

pub(super) fn declarations_with_prerequisites(
    evaluation: &BuildCommandEvaluation,
) -> anyhow::Result<AqueryDeclarationReceipt<'_>> {
    declarations_inner(
        evaluation,
        Some(MAX_DECLARATION_ROWS),
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        None,
    )
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
struct DeclaredRustcInputs<'a> {
    action: &'a ConfiguredAction,
    ordinal: usize,
    roles: Option<Result<rustc_contributors::InputRoles, &'static str>>,
    source_root: Option<(&'a CanonicalLabel, bool)>,
    separate_source: bool,
    source_refusal: Option<&'static str>,
    admitted: bool,
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
impl DeclaredRustcInputs<'_> {
    fn begin(&mut self, ordinal: usize, action: &ConfiguredAction) -> Option<&mut Self> {
        if self.ordinal != ordinal || !std::ptr::eq(self.action, action) || self.roles.is_some() {
            return None;
        }
        self.roles = Some(rustc_contributors::InputRoles::new());
        Some(self)
    }

    fn record(&mut self, producer: u32, output: u32) {
        let Some(Ok(roles)) = self.roles.as_mut() else {
            return;
        };
        let result = u16::try_from(producer)
            .ok()
            .zip(u16::try_from(output).ok())
            .ok_or("rustc_cache_input_declaration")
            .and_then(|(producer, output)| roles.record(DeclaredSpawnRole::Input, [producer, output]));
        if let Err(reason) = result {
            self.roles = Some(Err(reason));
        }
    }

    fn record_source(&mut self, role: ActionInputRole, actual: &CanonicalLabel) {
        if role != ActionInputRole::SpawnInput {
            return;
        }
        let (Some((expected, matched)), Some(Ok(roles))) =
            (&mut self.source_root, &mut self.roles)
        else {
            return;
        };
        if *matched || self.source_refusal.is_some() {
            return;
        }
        match roles.matches_source(expected, actual) {
            Ok(equal) => *matched = equal,
            Err(reason) if self.separate_source => self.source_refusal = Some(reason),
            Err(reason) => self.roles = Some(Err(reason)),
        }
    }

    fn source_status(&self) -> Result<(), &'static str> {
        if let Some(reason) = self.source_refusal {
            return Err(reason);
        }
        if self.source_root.is_some_and(|(_, matched)| !matched) {
            return Err("rustc_cache_crate_root_missing_declared_source");
        }
        Ok(())
    }

    fn finish(self) -> Result<rustc_contributors::InputRoles, &'static str> {
        if !self.admitted {
            return Err("rustc_cache_input_declaration");
        }
        let source = self.source_status();
        let roles = self.roles.ok_or("rustc_cache_input_declaration")??;
        if !self.separate_source {
            source?;
        }
        Ok(roles)
    }
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
pub(super) fn declarations_with_rustc_ranges<'a>(
    evaluation: &'a BuildCommandEvaluation,
    request: Option<RustcCallRangeRequest<'a>>,
    wrapper: Option<rustc_wrapper::Request<'a>>,
) -> anyhow::Result<(
    AqueryDeclarationReceipt<'a>,
    Option<RustcCallRangeProbe<'a>>,
    Option<rustc_wrapper::Probe<'a>>,
)> {
    let requested_roles = request.filter(|request| request.primary.cache_authority.is_some());
    if wrapper.is_some_and(|wrapper| {
        requested_roles.is_some()
            || request.is_some_and(|request| std::ptr::eq(request.action, wrapper.action))
    }) {
        return Err(GraphReceiptError::Unsupported("competing cache Rustc role captures").into());
    }
    let mut inputs = requested_roles
        .map(|request| (
            request.action,
            request.ordinal,
            request.source_crate_root.map(|root| root.label),
        ))
        .or_else(|| wrapper.map(|request| (request.action, request.ordinal, request.source_label())))
        .map(|(action, ordinal, source_root)| DeclaredRustcInputs {
            action, ordinal, roles: None, source_root: source_root.map(|label| (label, false)),
            separate_source: wrapper.is_some(),
            source_refusal: None,
            admitted: false,
        });
    let receipt = declarations_inner(evaluation, Some(MAX_DECLARATION_ROWS), inputs.as_mut())?;
    let source = inputs.as_ref().map_or(Ok(()), DeclaredRustcInputs::source_status);
    let mut roles = inputs.map(DeclaredRustcInputs::finish);
    let wrapper = wrapper.map(|request| rustc_wrapper::Probe::new(
        request, *receipt.identity().0, roles.take().expect("requested wrapper input roles"), source,
    ));
    let mapper = request.map(|request| RustcCallRangeProbe::new(request, *receipt.identity().0, roles));
    Ok((receipt, mapper, wrapper))
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
pub(super) fn declarations_with_rustc_range<'a>(
    evaluation: &'a BuildCommandEvaluation,
    request: RustcCallRangeRequest<'a>,
) -> anyhow::Result<(AqueryDeclarationReceipt<'a>, RustcCallRangeProbe<'a>)> {
    let (receipt, mapper, _) = declarations_with_rustc_ranges(evaluation, Some(request), None)?;
    let mapper = mapper.ok_or(GraphReceiptError::Unsupported("missing requested Rustc mapper capture"))?;
    Ok((receipt, mapper))
}

fn declaration_producers(
    evaluation: &BuildCommandEvaluation,
) -> Result<(Producers<'_>, usize, usize), GraphReceiptError> {
    let actions = || evaluation.analyses().flat_map(|node| node.actions());
    let mut producers = Producers::new();
    let mut action_count = 0;
    let mut cpp_count = 0;
    let mut output_count = 0;
    for (ordinal, action) in actions().enumerate() {
        if ordinal == MAX_ACTIONS || action.outputs().len() > MAX_OUTPUTS - output_count {
            return Err(GraphReceiptError::Limit(GraphReceiptLimit::Rows));
        }
        output_count += action.outputs().len();
        let owner = action.context().owner().artifact_owner();
        for (slot, output) in action.outputs().iter().enumerate() {
            register_producer(
                &mut producers,
                &owner,
                output,
                Producer {
                    declaration: action,
                    ordinal: ordinal as u32,
                    slot: slot as u32,
                },
            )?;
        }
        action_count += 1;
        cpp_count += usize::from(action.cpp_compile_spec().is_some());
    }
    if action_count == 0 {
        return Err(GraphReceiptError::Unsupported(
            "no configured action declarations",
        ));
    }
    Ok((producers, action_count, cpp_count))
}

fn declarations_inner<'a>(
    evaluation: &'a BuildCommandEvaluation,
    prerequisite_edge_limit: Option<usize>,
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    mut declared_rustc_inputs: Option<&mut DeclaredRustcInputs<'a>>,
) -> anyhow::Result<AqueryDeclarationReceipt<'a>> {
    let (producers, action_count, cpp_count) = declaration_producers(evaluation)?;
    CppFragments::storage_bytes_for_capacity(cpp_count)
        .filter(|&bytes| bytes <= 1 << 20)
        .ok_or(GraphReceiptError::Limit(GraphReceiptLimit::Bytes))?;
    let mut cpp_fragments = CppFragments::with_capacity(cpp_count);
    let mut cpp_features = cpp_features::FeatureConfigurations::new(cpp_count)?;
    let mut configurations = ReceiptConfigurations::default();
    let mut writer = GraphReceiptWriter::new(
        GraphReceiptVerb::Aquery,
        "aquery_declarations",
        GraphReceiptLimits::new(MAX_DECLARATION_ROWS, MAX_VISITS, MAX_DECLARATION_BYTES, 16),
    )?;
    let mut members = 0;
    let mut member_sources = MemberSources::with_limits(8_192, 2 << 20);
    let mut runfiles_dag = None;
    let mut prerequisites = prerequisite_edge_limit
        .map(|limit| PrerequisiteCapture::new(evaluation, action_count, limit));
    let indexed = evaluation.analyses().enumerate().flat_map(|(owner, node)| {
        node.actions()
            .iter()
            .enumerate()
            .map(move |(local, action)| (owner, local, action))
    });
    for (ordinal, (owner_index, local, action)) in indexed.enumerate() {
        let remaining_rows = MAX_DECLARATION_ROWS
            .checked_sub(ordinal + 1 + members)
            .ok_or(GraphReceiptError::Limit(GraphReceiptLimit::Rows))?;
        let owner = action.context().owner().artifact_owner();
        let config = configurations.register(owner.configuration_backing())?;
        writer.record(1, |row| {
            row.field(1, |value| value.u32(ordinal as u32))?;
            row.field(2, |value| write_artifact_owner(value, &owner, config))?;
            row.field(3, |value| value.u32(action_kind(action)?))?;
            row.field(4, |value| value.text(text_mnemonic(action)))?;
            row.field(5, |value| {
                value.sequence(action.outputs().len(), |sequence| {
                    for output in action.outputs() {
                        sequence.item(|value| write_output(value, output, &mut configurations))?;
                    }
                    Ok(())
                })
            })?;
            row.field(6, |value| match action.context().execution_platform() {
                None => value.absent(),
                Some(key) => {
                    let owner = key.artifact_owner();
                    let config = configurations.register(owner.configuration_backing())?;
                    value.present(|value| write_artifact_owner(value, &owner, config))
                }
            })?;
            if let Some(
                spec @ (RunfilesSupportActionSpec::SymlinkTree { .. }
                | RunfilesSupportActionSpec::RunfilesTree { .. }),
            ) = action.runfiles_support_spec()
            {
                row.field(7, |value| {
                    write_runfiles_support_links(
                        value,
                        spec.support(),
                        &producers,
                        evaluation.workspace(),
                    )
                })?;
            }
            if let Some(RunfilesSupportActionSpec::RunfilesTree { support, .. }) =
                action.runfiles_support_spec()
            {
                if runfiles_dag.is_none() {
                    runfiles_dag = Some(runfiles_dag::RunfilesDag::new()?);
                }
                row.field(8, |value| {
                    runfiles_dag
                        .as_mut()
                        .expect("admitted runfiles DAG")
                        .write_roots(value, &support.runfiles)
                })?;
            }
            if let Some(spec) = action.cpp_compile_spec() {
                row.field(9, |value| {
                    write_cpp_fragment(
                        value,
                        &spec.data().toolchain_cpp,
                        &mut cpp_fragments,
                        &mut configurations,
                    )
                })?;
                row.field(10, |value| {
                    cpp_features.write(value, &spec.data().feature_configuration)
                })?;
            }
            Ok(())
        })?;
        let mut opened = if let Some(Ok(capture)) = prerequisites.as_mut() {
            let PrerequisiteCapture {
                graph, allowance, ..
            } = capture;
            let admission = prerequisite_admission(
                evaluation,
                &producers,
                owner_index,
                local,
                action,
                allowance,
            );
            Some(match admission {
                Ok(admission) => match graph.begin(admission, allowance) {
                    Ok(row) => Ok((row, allowance)),
                    Err(error) => Err(error),
                },
                Err(error) => Err(error),
            })
        } else {
            None
        };
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        let mut rustc_inputs = declared_rustc_inputs
            .as_deref_mut()
            .and_then(|capture| capture.begin(ordinal, action));
        let mut traversal_refused = false;
        let result = writer.record(5, |row| {
            row.field(1, |value| {
                value.streaming_sequence(remaining_rows, |items| {
                    let mut failure = None;
                    let mut slot = 0;
                    let roles = visit_action_input_roles(action, |role, input| {
                        if failure.is_some() {
                            return;
                        }
                        let result = items.item(|value| {
                            let resolved = input
                                .artifact
                                .map(|artifact| {
                                    resolve_input(artifact, &producers, evaluation.workspace())
                                })
                                .transpose()?;
                            let generated = match &resolved {
                                Some(ResolvedInput::Generated { action, .. }) => Some(*action),
                                _ => None,
                            };
                            let workspace_status =
                                matches!(&resolved, Some(ResolvedInput::Status(_)));
                            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                            let regular_input = match (&resolved, input.artifact) {
                                (Some(ResolvedInput::Generated { action, output: slot }),
                                    Some(AnalysisArtifact::Derived { output, .. }))
                                    if rustc_inputs.is_some() && role == ActionInputRole::SpawnInput
                                        && output.kind() == ActionOutputKind::File =>
                                {
                                    Some((*action, *slot))
                                }
                                _ => None,
                            };
                            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                            let source_input = match &resolved {
                                Some(ResolvedInput::Source(label)) => Some(*label),
                                _ => None,
                            };
                            let written = write_member(
                                value,
                                ordinal as u32,
                                slot,
                                role,
                                input,
                                resolved,
                                &mut member_sources,
                            )?;
                            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                            if let Some(capture) = rustc_inputs.as_deref_mut() {
                                if let Some((producer, output)) = regular_input {
                                    capture.record(producer, output);
                                }
                                if let Some(source) = source_input {
                                    capture.record_source(role, source);
                                }
                            }
                            if let Some(Ok((capture, allowance))) = opened.as_mut() {
                                if workspace_status {
                                    capture.unsupported_source();
                                } else if let Some(action) = generated {
                                    let _ = capture.edge(action as usize, allowance);
                                }
                            }
                            Ok(written)
                        });
                        match result {
                            Ok(()) => {
                                members += 1;
                                slot += u32::from(input.artifact.is_some());
                            }
                            Err(cause) => failure = Some(cause),
                        }
                    });
                    if let Some(cause) = failure {
                        return Err(cause);
                    }
                    roles.map_err(|_| {
                        traversal_refused = true;
                        GraphReceiptError::Unsupported("declared input role traversal")
                    })
                })
            })
        });
        if let Err(cause) = result {
            if traversal_refused {
                return Err(cause.into());
            }
            return Err(member_refusal(&writer, ordinal, members, cause));
        }
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        if let Some(capture) = rustc_inputs {
            capture.admitted = true;
        }
        if let Some(Err(error)) = opened.map(|result| result.and_then(|(row, _)| row.finish())) {
            prerequisites = Some(Err(error));
        }
    }
    if let Some(runfiles_dag) = runfiles_dag {
        let remaining_rows = MAX_DECLARATION_ROWS - action_count - members;
        runfiles_dag.write_definitions(&mut writer, remaining_rows, |value, artifact| {
            write_input(value, artifact, &producers, evaluation.workspace())
        })?;
    }
    Ok(AqueryDeclarationReceipt {
        // Move the already validated buckets into the shared receipt owner.
        producers: Arc::new(producers),
        configurations: configurations.finish(GraphReceiptVerb::Aquery)?,
        declarations: writer.finish()?,
        action_count,
        input_roles_unprojected: 0,
        prerequisites,
    })
}

fn prerequisite_admission(
    evaluation: &BuildCommandEvaluation,
    producers: &Producers<'_>,
    owner: usize,
    local: usize,
    action: &ConfiguredAction,
    allowance: &mut (usize, usize),
) -> Result<prerequisite_membership::Admission, GraphReceiptError> {
    use prerequisite_membership::Admission;
    use slug_build_api_v2::RetainedSpawnInvocation;
    use slug_build_api_v2::SpawnExecutable;

    prerequisite_membership::charge(allowance, 1 + action.outputs().len(), 0)?;
    let Ok(representative) = evaluation.execution_prerequisite_action(owner, local) else {
        return Ok(Admission::Unsupported);
    };
    if !std::ptr::eq(representative, action) {
        let [output] = representative.outputs() else {
            return Ok(Admission::Unsupported);
        };
        return Ok(producers
            .get(&(representative.context().owner().artifact_owner(), output))
            .filter(|producer| std::ptr::eq(producer.declaration, representative))
            .map_or(Admission::Unsupported, |producer| Admission::Equivalent {
                representative: producer.ordinal as usize,
            }));
    }
    if action.outputs().iter().any(|output| {
        output.metadata() == ActionOutputMetadata::Constant
            || !matches!(
                output.kind(),
                ActionOutputKind::File | ActionOutputKind::Directory
            ) && !(output.kind() == ActionOutputKind::RunfilesTree
                && matches!(
                    action.runfiles_support_spec(),
                    Some(RunfilesSupportActionSpec::RunfilesTree { .. })
                ))
    }) {
        return Ok(Admission::Unsupported);
    }
    if let Some(spawn) = action.spawn_spec() {
        if spawn.unused_inputs_list().is_some()
            || matches!(
                spawn.invocation(),
                RetainedSpawnInvocation::Executable(SpawnExecutable::Path(_))
            )
        {
            return Ok(Admission::Unsupported);
        }
        return Ok(Admission::Execute { deferred: None });
    }
    if let Some(spec) = action.runfiles_support_spec() {
        if matches!(
            spec,
            RunfilesSupportActionSpec::SymlinkTree { .. }
                | RunfilesSupportActionSpec::RunfilesTree { .. }
        ) && !super::action_prerequisites::runfiles::precheck_coupled_support(
            spec.support(),
            |visits, bytes| prerequisite_membership::charge(allowance, visits, bytes),
        )? {
            return Ok(Admission::Unsupported);
        }
        return Ok(match spec {
            RunfilesSupportActionSpec::SymlinkTree { support, .. } => declared_artifact_coordinate(
                producers,
                &support.tree,
            )
            .map_or(Admission::Unsupported, |(deferred, _)| Admission::Execute {
                deferred: Some(deferred as usize),
            }),
            _ => Admission::Execute { deferred: None },
        });
    }
    if action.symlink_spec().is_some()
        || super::configured_action_closure::scalar_file_write(action)
    {
        return Ok(Admission::Execute { deferred: None });
    }
    Ok(Admission::Unsupported)
}

// Validate path and quartet bindings only for selected execution
// representatives, before adding their fingerprints to the commitment.
fn validate_prerequisite_execution_family<'a>(
    action: &ConfiguredAction,
    producers: &Producers<'a>,
    coupled_peer: &mut Option<&'a ConfiguredAction>,
    registered: Option<(&'a [ConfiguredAction], usize)>,
    allowance: &mut (usize, usize),
) -> Result<bool, GraphReceiptError> {
    const FAMILY: GraphReceiptError =
        GraphReceiptError::Unsupported("prerequisite execution family");

    if let Some(spec) = action.runfiles_support_spec() {
        use super::action_prerequisites::runfiles;
        if runfiles::require_support_output(action, spec).is_err() {
            return Err(FAMILY);
        }
        let support = spec.support();
        if matches!(
            spec,
            RunfilesSupportActionSpec::SymlinkTree { .. }
                | RunfilesSupportActionSpec::RunfilesTree { .. }
        ) {
            if let Some(peer) = *coupled_peer {
                prerequisite_membership::charge(allowance, 1, 0)?;
                if std::ptr::eq(action, peer) {
                    *coupled_peer = None;
                    return Ok(true);
                }
            }
            let native = if let Some((actions, local)) = registered {
                // Both the slice and producer table come from the same checked
                // evaluation. Only artifact-symlink declarations may share an
                // output, so an exactly bound runfiles batch is unique.
                runfiles::validate_registered_support(action, actions, local, |visits, bytes| {
                    prerequisite_membership::charge(allowance, visits, bytes)
                })?
            } else {
                None
            };
            let validated = match native {
                Some(validated) => validated,
                None => {
                    for artifact in [&support.input_manifest, &support.tree]
                        .into_iter()
                        .chain(support.manifest.iter())
                        .chain(support.repo_mapping_manifest.iter())
                    {
                        let AnalysisArtifact::Derived { output, .. } = artifact else {
                            return Err(FAMILY);
                        };
                        prerequisite_membership::charge(allowance, output.path().len() + 2, 0)?;
                    }
                    runfiles::validate_support(
                        action,
                        support,
                        |artifact| {
                            let AnalysisArtifact::Derived { owner, output } = artifact else {
                                return Err(
                                    "prerequisite support requires a derived artifact".into()
                                );
                            };
                            producers
                                .get(&(owner.clone(), output))
                                .map(|producer| producer.declaration)
                                .ok_or_else(|| "prerequisite support producer is absent".into())
                        },
                        Arc::ptr_eq,
                    )
                    .map_err(|_| FAMILY)?
                }
            };
            // Meter the optional peer association after the cold proof closes.
            // A short association budget still admits the fully checked action.
            *coupled_peer = if prerequisite_membership::charge(allowance, 2, 0).is_ok() {
                validated.coupled_peer(action)
            } else {
                None
            };
        }
    } else if let Some(spec) = action.symlink_spec() {
        use super::action_prerequisites::symlink;
        prerequisite_membership::charge(allowance, symlink::path_validation_visits(spec), 0)?;
        symlink::target(action, spec).map_err(|_| FAMILY)?;
    }
    Ok(false)
}

fn cpp_fragment_configuration(fragment: &RetainedCppFragment) -> &Arc<[u8]> {
    fragment
        .projection()
        .configuration_ref()
        .canonical_bytes_backing()
}

fn write_cpp_fragment<'a>(
    value: GraphReceiptValue<'_>,
    fragment: &'a RetainedCppFragment,
    fragments: &mut CppFragments<'a>,
    configurations: &mut ReceiptConfigurations,
) -> Result<WrittenGraphValue, GraphReceiptError> {
    let config = configurations.register(cpp_fragment_configuration(fragment))?;
    // The retained action owns the borrowed occurrence for the whole receipt.
    // Only first-encounter ordinals and exact configuration IDs are serialized.
    let occurrence = match fragments.get_index_of(&fragment) {
        Some(index) => index,
        None => {
            let index = fragments.len();
            fragments.insert(fragment, ());
            index
        }
    };
    value.record(1, |row| {
        row.field(1, |value| value.u32(occurrence as u32))?;
        row.field(2, |value| value.u32(config))
    })
}

// These named slots link the typed support value to existing declaration
// coordinates. They do not assert additional action inputs: the ordinary
// RunfilesTree constituent visitor still owns membership and its deduplication.
fn write_runfiles_support_links(
    value: GraphReceiptValue<'_>,
    support: &RunfilesSupport,
    producers: &Producers<'_>,
    workspace: &NormalizedAbsolutePath,
) -> Result<WrittenGraphValue, GraphReceiptError> {
    let manifest = support
        .manifest
        .as_ref()
        .ok_or(GraphReceiptError::Unsupported(
            "runfiles public manifest role",
        ))?;
    let mapping = support
        .repo_mapping_manifest
        .as_ref()
        .ok_or(GraphReceiptError::Unsupported(
            "runfiles repository mapping role",
        ))?;
    value.record(1, |row| {
        row.field(1, |value| {
            write_input(value, &support.tree, producers, workspace)
        })?;
        row.field(2, |value| {
            write_input(value, &support.input_manifest, producers, workspace)
        })?;
        row.field(3, |value| {
            write_input(value, manifest, producers, workspace)
        })?;
        row.field(4, |value| write_input(value, mapping, producers, workspace))
    })
}

enum ResolvedInput<'a> {
    Source(&'a CanonicalLabel),
    Generated { action: u32, output: u32 },
    Status(WorkspaceStatusArtifactKind),
}

fn declared_artifact_coordinate(
    producers: &Producers<'_>,
    artifact: &AnalysisArtifact,
) -> Option<(u32, u32)> {
    match artifact {
        AnalysisArtifact::Derived { owner, output } => {
            declared_coordinate(producers, owner, output)
        }
        _ => None,
    }
}

fn declared_coordinate(
    producers: &Producers<'_>,
    owner: &AnalysisConfiguredTargetKey,
    output: &ActionOutput,
) -> Option<(u32, u32)> {
    let producer = producers.get(&(owner.clone(), output))?;
    Some((producer.ordinal, producer.slot))
}

fn resolve_input<'a>(
    input: &'a AnalysisArtifact,
    producers: &Producers<'_>,
    workspace: &NormalizedAbsolutePath,
) -> Result<ResolvedInput<'a>, GraphReceiptError> {
    match input {
        AnalysisArtifact::Source(label) => Ok(ResolvedInput::Source(label)),
        AnalysisArtifact::Derived { owner, output } => {
            let (action, output) = declared_coordinate(producers, owner, output)
                .ok_or(GraphReceiptError::Unsupported("generated input producer"))?;
            Ok(ResolvedInput::Generated { action, output })
        }
        AnalysisArtifact::WorkspaceStatus(status) => {
            if status.root().workspace() != workspace {
                return Err(GraphReceiptError::Unsupported("foreign workspace status"));
            }
            Ok(ResolvedInput::Status(status.kind()))
        }
    }
}

fn write_input(
    value: GraphReceiptValue<'_>,
    input: &AnalysisArtifact,
    producers: &Producers<'_>,
    workspace: &NormalizedAbsolutePath,
) -> Result<WrittenGraphValue, GraphReceiptError> {
    match resolve_input(input, producers, workspace)? {
        ResolvedInput::Source(label) => {
            value.record(1, |row| row.field(1, |value| write_label(value, label)))
        }
        ResolvedInput::Generated { action, output } => value.record(2, |row| {
            row.field(1, |value| value.u32(action))?;
            row.field(2, |value| value.u32(output))
        }),
        ResolvedInput::Status(kind) => value.record(3, |row| {
            row.field(1, |value| {
                value.u32(match kind {
                    WorkspaceStatusArtifactKind::Stable => 1,
                    WorkspaceStatusArtifactKind::Volatile => 2,
                })
            })
        }),
    }
}

fn write_output(
    value: GraphReceiptValue<'_>,
    output: &ActionOutput,
    configurations: &mut ReceiptConfigurations,
) -> Result<WrittenGraphValue, GraphReceiptError> {
    if output.path().len() > MAX_PATH_BYTES {
        return Err(GraphReceiptError::Limit(GraphReceiptLimit::Bytes));
    }
    let root = output.root();
    let configuration = configurations.register(root.configuration().canonical_bytes_backing())?;
    value.record(1, |row| {
        row.field(1, |value| value.u32(configuration))?;
        row.field(2, |value| value.text(root.path()))?;
        row.field(3, |value| value.text(output.root_relative_path()))?;
        row.field(4, |value| {
            value.u32(match output.kind() {
                ActionOutputKind::File => 1,
                ActionOutputKind::Directory => 2,
                ActionOutputKind::Symlink => 3,
                ActionOutputKind::RunfilesTree => 4,
            })
        })?;
        row.field(5, |value| {
            value.u32(match output.metadata() {
                ActionOutputMetadata::Ordinary => 1,
                ActionOutputMetadata::Constant => 2,
            })
        })
    })
}

fn action_kind(action: &ConfiguredAction) -> Result<u32, GraphReceiptError> {
    Ok(match action.kind() {
        ActionKind::Write { .. } => 1,
        ActionKind::WriteJson { .. } => 2,
        ActionKind::Spawn => 3,
        ActionKind::ArtifactSymlink => 4,
        ActionKind::AbsoluteSymlink => 5,
        ActionKind::SolibSymlink => 6,
        ActionKind::CppCompile => 7,
        ActionKind::BuildInfoTransform => 8,
        ActionKind::ArgsWrite => 9,
        ActionKind::RepoMappingManifest => 10,
        ActionKind::SourceSymlinkManifest => 11,
        ActionKind::SymlinkTree => 12,
        ActionKind::RunfilesTree => 13,
        _ => return Err(GraphReceiptError::Unsupported("configured action family")),
    })
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
#[repr(u32)]
enum ActionInputRole {
    SpawnInput = 1,
    SpawnTool = 2,
    SpawnExecutable = 3,
    CppMandatory = 4,
    CppCacheKey = 5,
    CppDeclaredHeader = 6,
    ArtifactSymlinkTarget = 7,
    SolibLibrary = 8,
    BuildInfoStatus = 9,
    BuildInfoTemplate = 10,
    SourceManifestSymlink = 11,
    SymlinkTreeManifest = 12,
    RunfilesFile = 13,
    RunfilesSymlink = 14,
    RunfilesRootSymlink = 15,
    RunfilesPublicManifest = 16,
    RunfilesRepositoryMappingManifest = 17,
    CppBuiltin = 18,
    CppAdditionalPrunable = 19,
    CppPrimarySource = 20,
}

#[derive(Default)]
struct MemberSources {
    labels: SmallMap<CanonicalLabel, ()>,
    limit: usize,
    label_bytes_left: usize,
}

impl MemberSources {
    fn with_limits(limit: usize, storage: usize) -> Self {
        let Some(label_bytes_left) =
            SmallMap::<CanonicalLabel, ()>::storage_bytes_for_capacity(limit)
                .and_then(|table| storage.checked_sub(table))
        else {
            return Self::default();
        };
        Self {
            labels: SmallMap::with_capacity(limit),
            limit,
            label_bytes_left,
        }
    }

    fn write(
        &mut self,
        value: GraphReceiptValue<'_>,
        mut header: [u8; 22],
        label: &CanonicalLabel,
    ) -> Result<WrittenGraphValue, GraphReceiptError> {
        // Use one semantic ceiling independent of text sharing and storage
        // layout. This covers three plain SharedText owners, a scoped target
        // owner, and the shared scope Arc header including their alignment.
        const OWNER_OVERHEAD: usize = 16 * size_of::<usize>();
        const MAX_INTERNED_TEXT: usize = 512;

        let ([repo, pkg, target], mapping) = label_components(label);
        let parts = [Some(repo), Some(pkg), Some(target), mapping];
        let mut definition = None;
        if self.limit != 0
            && let Some(text_bytes) = parts.into_iter().flatten().try_fold(0usize, |sum, part| {
                sum.checked_add(part.len())
                    .filter(|&bytes| bytes <= MAX_INTERNED_TEXT)
            })
        {
            let key = Hashed::new(label);
            if let Some(ordinal) = self.labels.get_index_of_hashed(key) {
                header[21] = 6;
                return value.bytes_parts([&header, &(ordinal as u32).to_be_bytes()]);
            }
            if self.labels.len() < self.limit
                && let Some(left) = self
                    .label_bytes_left
                    .checked_sub(text_bytes + OWNER_OVERHEAD)
            {
                definition = Some((key, left));
            }
        }
        // The nth definition introduces ordinal n, without a separate row.
        // Unadmitted labels use the unchanged full literal encoding.
        header[21] = if definition.is_some() { 5 } else { 1 };
        let mut lengths = [0u8; 16];
        for (output, part) in lengths.chunks_exact_mut(4).zip(parts) {
            let len = match part {
                None => u32::MAX,
                Some(text) => u32::try_from(text.len())
                    .ok()
                    .filter(|len| *len != u32::MAX)
                    .ok_or(GraphReceiptError::Limit(GraphReceiptLimit::Bytes))?,
            };
            output.copy_from_slice(&len.to_be_bytes());
        }
        let written = value.bytes_parts([
            &header,
            &lengths,
            repo.as_bytes(),
            pkg.as_bytes(),
            target.as_bytes(),
            mapping.unwrap_or("").as_bytes(),
        ])?;
        if let Some((key, left)) = definition {
            self.labels.insert_hashed_unique_unchecked(key.cloned(), ());
            self.label_bytes_left = left;
        }
        Ok(written)
    }
}

/// A member of Aquery declaration tag 5's per-action stream. Five
/// big-endian u32 fields hold action, next
/// artifact slot, role, source kind and source ordinal. Then come a flag byte
/// (executable/tree) and an artifact-kind byte. Empty rows do not advance the
/// next slot. Generation writes two u32 coordinates. A source literal (1)
/// or dictionary definition (5) carries four u32 text lengths and their
/// bytes, with u32::MAX for no mapping. A source reference (6) carries one
/// previously defined ordinal.
fn write_member(
    value: GraphReceiptValue<'_>,
    action: u32,
    slot: u32,
    role: ActionInputRole,
    input: DeclaredInput<'_>,
    resolved: Option<ResolvedInput<'_>>,
    sources: &mut MemberSources,
) -> Result<WrittenGraphValue, GraphReceiptError> {
    let ordinal = u32::try_from(input.source_ordinal)
        .map_err(|_| GraphReceiptError::Limit(GraphReceiptLimit::Rows))?;
    let mut header = [0u8; 22];
    for (target, word) in header[..20].chunks_exact_mut(4).zip([
        action,
        slot,
        role as u32,
        input.source as u32,
        ordinal,
    ]) {
        target.copy_from_slice(&word.to_be_bytes());
    }
    header[20] =
        u8::from(input.provider_executable) | (u8::from(input.provider_runfiles_tree) << 1);
    match resolved {
        None => value.bytes(&header),
        Some(ResolvedInput::Source(label)) => sources.write(value, header, label),
        Some(ResolvedInput::Generated { action, output }) => {
            header[21] = 2;
            value.bytes_parts([&header, &action.to_be_bytes(), &output.to_be_bytes()])
        }
        Some(ResolvedInput::Status(kind)) => {
            header[21] = match kind {
                WorkspaceStatusArtifactKind::Stable => 3,
                WorkspaceStatusArtifactKind::Volatile => 4,
            };
            value.bytes(&header)
        }
    }
}

fn visit_action_input_roles(
    action: &ConfiguredAction,
    mut visit: impl FnMut(ActionInputRole, DeclaredInput<'_>),
) -> Result<(), &'static str> {
    use ActionInputRole::*;
    use DeclaredInputSource::Direct;
    use DeclaredInputSource::NativeProjection;
    if let Some(spawn) = action.spawn_spec() {
        visit_declared_spawn_inputs(spawn, |role, input| {
            let role = match role {
                DeclaredSpawnRole::Input => SpawnInput,
                DeclaredSpawnRole::Tool => SpawnTool,
                DeclaredSpawnRole::Executable => SpawnExecutable,
            };
            visit(role, input);
        })
        .map_err(|_| "invalid Spawn declared inputs")?;
    } else if let Some(spec) = action.runfiles_support_spec() {
        spec.visit_declared_inputs_with_role(|role, artifact| {
            use RunfilesSupportInputRole as Runfiles;
            let role = match role {
                Runfiles::SourceManifestSymlink => SourceManifestSymlink,
                Runfiles::InputManifest => SymlinkTreeManifest,
                Runfiles::File => RunfilesFile,
                Runfiles::Symlink => RunfilesSymlink,
                Runfiles::RootSymlink => RunfilesRootSymlink,
                Runfiles::PublicManifest => RunfilesPublicManifest,
                Runfiles::RepositoryMappingManifest => RunfilesRepositoryMappingManifest,
            };
            visit(
                role,
                DeclaredInput::new(NativeProjection, 0, Some(artifact)),
            );
        });
    } else if let Some(spec) = action.symlink_spec() {
        if let SymlinkTarget::Artifact { input, .. } = spec.target() {
            visit(
                ArtifactSymlinkTarget,
                DeclaredInput::new(Direct, 0, Some(input)),
            );
        }
    } else if let Some(spec) = action.solib_symlink_spec() {
        visit(
            SolibLibrary,
            DeclaredInput::new(Direct, 0, Some(spec.input())),
        );
    } else if let Some(spec) = action.cpp_compile_spec() {
        visit(
            CppPrimarySource,
            DeclaredInput::new(Direct, 0, Some(spec.source())),
        );
        for (role, inputs) in [
            (CppMandatory, spec.mandatory_spawn_inputs()),
            (CppCacheKey, spec.cache_key_inputs()),
            (CppDeclaredHeader, spec.declared_headers()),
            (CppBuiltin, &spec.data().builtin_inputs),
            (
                CppAdditionalPrunable,
                &spec.data().additional_prunable_inputs,
            ),
        ] {
            visit_declared_artifact_sources(inputs, |input| visit(role, input))
                .map_err(|_| "invalid C++ declared inputs")?;
        }
    } else if let Some(spec) = action.build_info_transform_spec() {
        let [status, template] = spec.inputs() else {
            return Err("invalid BuildInfo declared roles");
        };
        visit(BuildInfoStatus, DeclaredInput::new(Direct, 0, Some(status)));
        visit(
            BuildInfoTemplate,
            DeclaredInput::new(Direct, 0, Some(template)),
        );
    } else if !(matches!(
        action.kind(),
        ActionKind::Write { .. } | ActionKind::WriteJson { .. }
    ) && action.inputs().is_empty()
        && action.tools().is_empty())
    {
        return Err("unprojected declaration roles");
    }
    Ok(())
}

#[test]
fn aquery_cpp_fragment_commits_configuration_and_occurrence_aliases() {
    use std::sync::Arc;

    use slug_configuration_v2::CommandConfigurationOccurrence;
    use slug_configuration_v2::CommandConfigurationOverlay;
    use slug_configuration_v2::CppFragmentProjection;
    use slug_configuration_v2::HostPathFlavor;
    use slug_configuration_v2::NativeCommandOption;
    use slug_configuration_v2::SlugConfiguration;
    use slug_configuration_v2::native::host::AutoCpuToken;
    use slug_configuration_v2::native::host::HostConversionInputs;

    let host = HostConversionInputs::new(
        Some(AutoCpuToken::K8),
        Some(HostPathFlavor::Unix),
        None,
        Arc::from([]),
        Arc::from([]),
    )
    .unwrap();
    let target = SlugConfiguration::default_target(&host).unwrap();
    let base = RetainedCppFragment::new(CppFragmentProjection::new(target.clone()).unwrap());
    let fresh = RetainedCppFragment::new(base.projection().clone());
    let overlay = CommandConfigurationOverlay::from(vec![CommandConfigurationOccurrence::native(
        NativeCommandOption::ForcePic,
        Some("true"),
        false,
    )]);
    let altered = target
        .with_command_configuration(target.starlark_options().clone(), &overlay)
        .unwrap();
    let altered = RetainedCppFragment::new(CppFragmentProjection::new(altered).unwrap());

    let digest = |fragments: [&RetainedCppFragment; 2]| {
        let mut occurrences = CppFragments::with_capacity(fragments.len());
        let mut configurations = ReceiptConfigurations::default();
        let mut writer = GraphReceiptWriter::new(
            GraphReceiptVerb::Aquery,
            "aquery_declarations",
            GraphReceiptLimits::new(2, 32, 1024, 8),
        )
        .unwrap();
        for fragment in fragments {
            writer
                .record(1, |row| {
                    row.field(9, |value| {
                        write_cpp_fragment(value, fragment, &mut occurrences, &mut configurations)
                    })
                })
                .unwrap();
        }
        (
            writer.finish().unwrap().sha256,
            configurations
                .finish(GraphReceiptVerb::Aquery)
                .unwrap()
                .sha256,
        )
    };
    let baseline = digest([&base, &base]);
    assert_eq!(baseline, digest([&fresh, &fresh]));
    assert_eq!(baseline, digest([&base, &base.clone()]));
    let split = digest([&base, &fresh]);
    assert_ne!(baseline.0, split.0);
    assert_eq!(baseline.1, split.1);
    let changed = digest([&altered, &altered]);
    assert_eq!(baseline.0, changed.0);
    assert_ne!(baseline.1, changed.1);
    assert_ne!(split.0, digest([&base, &altered]).0);
}

#[test]
fn same_owner_equivalent_symlink_keeps_first_exact_producer() {
    use std::sync::Arc;

    use slug_analysis_v2::ConfigurationKey;
    use slug_analysis_v2::ConfiguredActionOwnerContext;
    use slug_analysis_v2::ConfiguredNodeResult;
    use slug_analysis_v2::ConfiguredTargetKey;
    use slug_build_api_v2::ActionSpec;
    use slug_build_api_v2::DerivedArtifactRoot;
    use slug_build_api_v2::ProviderCollection;
    use slug_build_api_v2::RunfilesPackageDepset;
    use slug_build_api_v2::SymlinkSpec;
    use slug_configuration_v2::HostPathFlavor;
    use slug_configuration_v2::SlugConfiguration;
    use slug_configuration_v2::native::host::AutoCpuToken;
    use slug_configuration_v2::native::host::HostConversionInputs;
    use slug_identity_v2::CanonicalLabel;

    let parse = |label: &str| CanonicalLabel::parse(label).unwrap();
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
    let output = ActionOutput::new(root, "link", ActionOutputKind::File);
    let key = ConfiguredTargetKey::new(parse("@@//:producer"), ConfigurationKey::from_slug(config));
    let owner = key.artifact_owner();
    let context = Arc::new(ConfiguredActionOwnerContext::unresolved_default(key.clone()).unwrap());
    let link = |label, progress| {
        ActionSpec::symlink(SymlinkSpec::new(
            output.clone(),
            SymlinkTarget::Artifact {
                input: AnalysisArtifact::Source(parse(label)),
                require_executable: false,
                use_exec_root_for_source: false,
            },
            Some(progress),
        ))
    };
    let node = ConfiguredNodeResult::new_rule(
        key,
        ProviderCollection::from_values(Vec::new(), false).unwrap(),
        None,
        RunfilesPackageDepset::empty(),
    )
    .with_action_specs(
        vec![
            link("@@//app/slug_cli_v2:bootstrap_main.rs", "first"),
            link("@@//app/slug_cli_v2:bootstrap_main.rs", "second"),
            link("@@//app:slug_cli_v2/bootstrap_main.rs", "foreign"),
        ],
        vec![context],
    )
    .unwrap();
    let mut producers = Producers::new();
    let producer = |ordinal: u32| Producer {
        declaration: &node.actions()[ordinal as usize],
        ordinal,
        slot: 0,
    };

    register_producer(&mut producers, &owner, &output, producer(0)).unwrap();
    register_producer(&mut producers, &owner, &output, producer(1)).unwrap();
    assert_eq!(producers[&(owner.clone(), &output)].ordinal, 0);
    assert!(register_producer(&mut producers, &owner, &output, producer(2)).is_err());
    assert_eq!(producers[&(owner.clone(), &output)].ordinal, 0);

    let root = AnalysisArtifact::Derived {
        owner: owner.clone(),
        output: output.clone(),
    };
    let word = root.path();
    assert_eq!(
        rustc_crate_root_producer(&producers, &root, &word),
        Some((0, 0))
    );
    assert_eq!(
        rustc_crate_root_producer(&producers, &root, "different"),
        None
    );
    let wrong_owner = AnalysisArtifact::Derived {
        owner: AnalysisConfiguredTargetKey::new(
            parse("@@//:foreign"),
            output.root().configuration().canonical_bytes(),
        ),
        output: output.clone(),
    };
    assert_eq!(wrong_owner.path(), word);
    assert_eq!(
        rustc_crate_root_producer(&producers, &wrong_owner, &word),
        None,
    );
    // The identical rendered input path under the wrong source owner is not
    // the declared Symlink to the checked-in bootstrap source.
    let mut foreign = Producers::new();
    register_producer(&mut foreign, &owner, &output, producer(2)).unwrap();
    assert_eq!(rustc_crate_root_producer(&foreign, &root, &word), None);
}

#[test]
fn aquery_declaration_limit_diagnostics_keep_first_member_writer_refusal() {
    let mut writer = GraphReceiptWriter::new(
        GraphReceiptVerb::Aquery,
        "aquery_declarations",
        GraphReceiptLimits::new(2, 4, 512, 2),
    )
    .unwrap();
    let mut record = || writer.record(5, |row| row.field(1, |value| value.bytes(&[0; 22])));
    record().unwrap();
    let cause = record().unwrap_err();
    assert_eq!(cause, GraphReceiptError::Limit(GraphReceiptLimit::Visits));
    let wire = member_refusal(&writer, 4, 1, cause);
    assert_eq!(wire.downcast_ref::<GraphReceiptError>(), Some(&cause));
    assert!(
        wire.to_string().ends_with(
            "member row action 4, members 1, writer rows 1/2, visits 4/4, bytes 83/512)"
        )
    );
}

#[test]
fn compact_aquery_member_distinguishes_fields_at_three_visits() {
    let first = CanonicalLabel::parse("@@//ab:c").unwrap();
    let second = CanonicalLabel::parse("@@//a:bc").unwrap();
    let input = DeclaredInput::new(DeclaredInputSource::FilesToRun, 13, None);
    let emit = |action, slot, role, input, resolved| {
        let mut writer = GraphReceiptWriter::new(
            GraphReceiptVerb::Aquery,
            "aquery_declarations",
            GraphReceiptLimits::new(1, MIN_DECLARATION_ROW_VISITS, 512, 2),
        )
        .unwrap();
        writer
            .record(5, |row| {
                row.field(1, |value| {
                    write_member(
                        value,
                        action,
                        slot,
                        role,
                        input,
                        resolved,
                        &mut MemberSources::default(),
                    )
                })
            })
            .unwrap();
        let receipt = writer.finish().unwrap();
        assert_eq!(
            (receipt.rows, receipt.visits),
            (1, MIN_DECLARATION_ROW_VISITS)
        );
        receipt.sha256
    };
    let role = ActionInputRole::SpawnInput;
    let source = || Some(ResolvedInput::Source(&first));
    let original = emit(1, 2, role, input, source());
    let env = DeclaredInput {
        provider_executable: true,
        ..input
    };
    let tree = DeclaredInput {
        provider_runfiles_tree: true,
        ..input
    };
    let source_ordinal = DeclaredInput {
        source_ordinal: 14,
        ..input
    };
    let source_kind = DeclaredInput {
        source: DeclaredInputSource::Depset,
        ..input
    };
    for changed in [
        emit(2, 2, role, input, source()),
        emit(1, 3, role, input, source()),
        emit(1, 2, ActionInputRole::SpawnTool, input, source()),
        emit(1, 2, role, env, source()),
        emit(1, 2, role, tree, source()),
        emit(1, 2, role, source_ordinal, source()),
        emit(1, 2, role, source_kind, source()),
        emit(1, 2, role, input, Some(ResolvedInput::Source(&second))),
        emit(1, 2, role, input, None),
    ] {
        assert_ne!(original, changed);
    }
    let coordinate = |action, output| Some(ResolvedInput::Generated { action, output });
    assert_ne!(
        emit(1, 2, role, input, coordinate(7, 8)),
        emit(1, 2, role, input, coordinate(8, 7))
    );
    let status = |kind| Some(ResolvedInput::Status(kind));
    assert_ne!(
        emit(
            1,
            2,
            role,
            input,
            status(WorkspaceStatusArtifactKind::Stable)
        ),
        emit(
            1,
            2,
            role,
            input,
            status(WorkspaceStatusArtifactKind::Volatile)
        )
    );
}

#[test]
fn aquery_action_member_stream_keeps_order_duplicates_and_empty_slots() {
    let source = CanonicalLabel::parse("@@//pkg:file").unwrap();
    let emit = |slots: &[(u32, bool)], max_members, max_visits| {
        let input = DeclaredInput::new(DeclaredInputSource::Depset, 13, None);
        let mut writer = GraphReceiptWriter::new(
            GraphReceiptVerb::Aquery,
            "aquery_declarations",
            GraphReceiptLimits::new(1, max_visits, 1024, 3),
        )?;
        let mut sources = MemberSources::default();
        writer.record(5, |row| {
            row.field(1, |value| {
                value.streaming_sequence(max_members, |items| {
                    for &(slot, present) in slots {
                        items.item(|value| {
                            write_member(
                                value,
                                7,
                                slot,
                                ActionInputRole::SpawnInput,
                                input,
                                present.then_some(ResolvedInput::Source(&source)),
                                &mut sources,
                            )
                        })?;
                    }
                    Ok(())
                })
            })
        })?;
        writer.finish()
    };
    let slots = &[(0, false), (0, true), (1, true)];
    let complete = emit(slots, 3, 6).unwrap();
    assert_eq!((complete.rows, complete.visits), (1, 6));
    assert_ne!(
        emit(&[(0, true), (0, false), (1, true)], 3, 6)
            .unwrap()
            .sha256,
        complete.sha256
    );
    assert_ne!(
        emit(&[(0, false), (0, true)], 3, 6).unwrap().sha256,
        complete.sha256
    );
    assert_eq!(
        emit(slots, 2, 6),
        Err(GraphReceiptError::Limit(GraphReceiptLimit::Rows))
    );
    assert_eq!(
        emit(slots, 3, 5),
        Err(GraphReceiptError::Limit(GraphReceiptLimit::Visits))
    );
}

#[test]
fn aquery_member_source_dictionary_keeps_mapping_identity_and_exact_fallback() {
    use slug_identity_v2::ApparentLabel;
    use slug_identity_v2::RepositoryMapping;
    use slug_identity_v2::RepositoryMappingId;

    let label = |mapping: &str| {
        let mapping = RepositoryMapping::new(RepositoryMappingId::new(mapping).unwrap());
        ApparentLabel::parse("//package:input")
            .unwrap()
            .resolve(&mapping)
    };
    let left = label("route-a");
    let right = label("route-b");
    assert_eq!(left.to_string(), right.to_string());
    assert_ne!(left, right);
    let input = DeclaredInput::new(DeclaredInputSource::Depset, 13, None);
    let emit = |labels: &[&CanonicalLabel], mut sources: MemberSources, visits| {
        let mut writer = GraphReceiptWriter::new(
            GraphReceiptVerb::Aquery,
            "aquery_declarations",
            GraphReceiptLimits::new(1, visits, 1024, 3),
        )
        .unwrap();
        let result = writer.record(5, |row| {
            row.field(1, |value| {
                value.streaming_sequence(labels.len(), |items| {
                    for (slot, label) in labels.iter().enumerate() {
                        items.item(|value| {
                            write_member(
                                value,
                                4,
                                slot as u32,
                                ActionInputRole::SpawnInput,
                                input,
                                Some(ResolvedInput::Source(label)),
                                &mut sources,
                            )
                        })?;
                    }
                    Ok(())
                })
            })
        });
        (result.and_then(|()| writer.finish()), sources)
    };
    let labels = [&left, &right, &right, &left];
    let (literal, _) = emit(&labels, MemberSources::default(), 7);
    let table = SmallMap::<CanonicalLabel, ()>::storage_bytes_for_capacity(1).unwrap();
    let (unpaid, _) = emit(&labels, MemberSources::with_limits(1, table), 7);
    assert_eq!(unpaid, literal);

    let dictionary = || MemberSources::with_limits(1, 1024);
    let (compact, sources) = emit(&labels, dictionary(), 7);
    assert_eq!(sources.labels.keys().collect::<Vec<_>>(), [&left]);
    let compact = compact.unwrap();
    let literal = literal.unwrap();
    assert_eq!(
        (compact.rows, compact.visits),
        (literal.rows, literal.visits)
    );
    // Only the last occurrence is a back-reference. The full table cannot
    // admit the two occurrences whose printable label has a different mapping.
    assert_eq!(
        literal.encoded_bytes - compact.encoded_bytes,
        12 + "package".len() + "input".len() + "route-a".len(),
    );
    let same = label("route-a");
    assert_eq!(
        emit(&[&left, &right, &right, &same], dictionary(), 7).0,
        Ok(compact)
    );
    assert_ne!(
        emit(&[&left, &right, &right, &right], dictionary(), 7)
            .0
            .unwrap()
            .sha256,
        compact.sha256
    );

    let two_definitions = || MemberSources::with_limits(2, 1024);
    let (first_reference, definitions) = emit(&[&left, &right, &left], two_definitions(), 6);
    let (second_reference, _) = emit(&[&left, &right, &right], two_definitions(), 6);
    assert_eq!(
        definitions.labels.keys().collect::<Vec<_>>(),
        [&left, &right]
    );
    assert_ne!(
        first_reference.unwrap().sha256,
        second_reference.unwrap().sha256
    );

    let oversized = label(&"mapping".repeat(80));
    let (fallback, definitions) = emit(&[&oversized], dictionary(), 4);
    assert_eq!(fallback, emit(&[&oversized], MemberSources::default(), 4).0);
    assert!(definitions.labels.is_empty());

    let (refused, sources) = emit(&[&left], dictionary(), 3);
    assert_eq!(
        refused,
        Err(GraphReceiptError::Limit(GraphReceiptLimit::Visits))
    );
    assert!(sources.labels.is_empty());
}

#[test]
fn aquery_rustc_parameter_survives_field_writer_refusal() {
    use std::sync::Arc;

    use sha2::Digest;
    use slug_build_api_v2::ArtifactInputs;
    use slug_build_api_v2::DerivedArtifactRoot;
    use slug_build_api_v2::NoopArgsDirectoryContext;
    use slug_build_api_v2::RetainedArgCall;
    use slug_build_api_v2::RetainedArgsRecipe;
    use slug_build_api_v2::RetainedCommandLine;
    use slug_build_api_v2::RetainedCommandLineSegment;
    use slug_build_api_v2::RetainedParamFileFormat;
    use slug_build_api_v2::RetainedScalarArg;
    use slug_build_api_v2::RetainedScalarValue;
    use slug_build_api_v2::RetainedSpawnArgsSnapshot;
    use slug_build_api_v2::RetainedSpawnInvocation;
    use slug_build_api_v2::RetainedSpawnParamFilePolicy;
    use slug_build_api_v2::SpawnExecutable;
    use slug_configuration_v2::NormalizedBazelPath;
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
    let root = DerivedArtifactRoot::bin(SlugConfiguration::default_target(&host).unwrap()).unwrap();
    let primary = ActionOutput::new(root, "app/slug_cli_v2/slug", ActionOutputKind::File);
    let args = RetainedArgsRecipe::new(
        vec![RetainedArgCall::Scalar(RetainedScalarArg::new(
            None::<&str>,
            RetainedScalarValue::String("--cfg=one".into()),
            None::<&str>,
        ))],
        RetainedParamFileFormat::Multiline,
    );
    let spec = SpawnSpec::new(
        RetainedSpawnInvocation::Executable(SpawnExecutable::Path(
            NormalizedBazelPath::new(HostPathFlavor::Unix, "process_wrapper").unwrap(),
        )),
        RetainedCommandLine::new(vec![RetainedCommandLineSegment::ArgsSnapshot(
            RetainedSpawnArgsSnapshot::new(
                args,
                Some(RetainedSpawnParamFilePolicy::new("@%s", true)),
            ),
        )]),
        ArtifactInputs::new(Vec::new()),
        ArtifactInputs::new(Vec::new()),
        vec![primary.clone()],
        None,
        Default::default(),
        Default::default(),
        "Rustc",
        None::<&str>,
    );
    let mut fields = ActionFields {
        producers: Arc::new(Producers::new()),
        writer: Some(
            GraphReceiptWriter::new(
                GraphReceiptVerb::Aquery,
                FIELD_SECTION,
                GraphReceiptLimits::new(2, 64, 256, 16),
            )
            .unwrap(),
        ),
        ordinal: 0,
        coverage: FieldCoverage::default(),
        rustc_parameter: RustcParameterProjection::default(),
        cache_rustc: cache_rustc::Projection::default(),
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        rustc_call_range: None,
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        rustc_wrapper: None,
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        family_command: None,
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        family_declarations: [0; 32],
        manifest_layout: ManifestLayoutReceipt::default(),
        cpp_values: None,
    };
    fields.record(|writer, _, _| {
        writer.record(5, |row| row.field(1, |value| value.bytes(&[0; 256])))
    });
    assert!(fields.writer.is_none());
    assert!(fields.spawn_segment_ends(&spec, false, false, #[cfg(all(test, feature = "installed-cquery-diagnostic"))] false).is_none());

    let ends = fields.spawn_segment_ends(&spec, true, false, #[cfg(all(test, feature = "installed-cquery-diagnostic"))] false).unwrap();
    let observed = spec
        .observe_unspilled_argv(&NoopArgsDirectoryContext, ends)
        .unwrap();
    let argv = observed.argv();
    let ends = observed.segment_ends();
    let write = |prove_placement| {
        let mut writer = GraphReceiptWriter::new(
            GraphReceiptVerb::Aquery,
            FIELD_SECTION,
            GraphReceiptLimits::new(1, 128, 2048, 16),
        )
        .unwrap();
        let missing = write_spawn_fields(
            &mut writer,
            0,
            &spec,
            argv,
            Some(ends),
            Some(0),
            None,
            || {
                if prove_placement {
                    observed.forced_param_placement(&spec)
                } else {
                    None
                }
            },
        )
        .unwrap();
        assert!(missing.has_authored_args);
        assert_eq!(missing.parameter_materialization, !prove_placement);
        writer.finish().unwrap()
    };
    let placement = write(true);
    let ordinary = write(false);
    assert_eq!(placement.visits, ordinary.visits + 2);
    assert_eq!(placement.encoded_bytes, ordinary.encoded_bytes + 32);
    assert_ne!(placement.sha256, ordinary.sha256);

    fields.spawn(
        &spec, argv, Some(&observed), None, true,
        #[cfg(feature = "installed-cquery-diagnostic")]
        None,
    );
    let (digest, coverage, projection) = fields.finish(2);
    assert!(digest.is_none());
    assert_eq!(coverage.other, 2);
    assert_eq!(
        coverage.samples.rows[Omission::FieldRefusal as usize],
        Some((Some(0), OmissionReason::Fixed("byte_limit"))),
    );
    let RustcParameterProjection::Observed(projection, None) = projection else {
        panic!("the independently observed Rustc parameter was lost");
    };
    assert_eq!(projection.primary, primary.path());
    assert_eq!(projection.path, format!("{}-0.params", primary.path()));
    assert_eq!(projection.argument, 1);
    assert_eq!(projection.lines, 1);
    let body = b"--cfg=one\n";
    assert_eq!(
        projection.digest,
        format!("{:x}/{}", sha2::Sha256::digest(body), body.len()),
    );

    let mut cache = cache_rustc::Projection::default();
    cache.observe(7, &spec, argv, Some(ends));
    assert_eq!(cache.ordinal(), Some(7));
    cache.observe(8, &spec, argv, Some(ends));
    assert_eq!(cache.ordinal(), None);
    let mut duplicate = RustcParameterProjection::default();
    duplicate.observe(&spec, argv, Some(ends), &Producers::new());
    duplicate.observe(&spec, argv, None, &Producers::new());
    assert!(matches!(
        duplicate,
        RustcParameterProjection::Refused("ambiguous_selected_rustc"),
    ));
}

#[test]
fn aquery_omission_examples_keep_first_and_encode_whole_writer_refusal() {
    let mut samples = OmissionSamples::default();
    samples.note(Omission::SpawnRecipe, Some(17), "segment_offsets");
    samples.note(Omission::SpawnRecipe, Some(23), "retained_args_depset");
    assert_eq!(
        samples.rows[Omission::SpawnRecipe as usize],
        Some((Some(17), OmissionReason::Fixed("segment_offsets")))
    );
    samples.note(Omission::SpawnRecipe, Some(13), "map_each_sequence");
    assert_eq!(
        samples.rows[Omission::SpawnRecipe as usize],
        Some((Some(13), OmissionReason::Fixed("map_each_sequence")))
    );

    samples.authored_counts[0] = 3;
    samples.authored_blocker_groups[0] = 1;
    samples.authored_blocker_groups[authored_args::BLOCKER_GROUPS - 1] = 2;
    let mapped = authored_args::BlockedRecipe::MappedDepset as usize;
    for family in [
        "CargoBuildScriptRun",
        "A",
        "B",
        "C",
        "D",
        "CargoBuildScriptRun",
        "bad-name",
    ] {
        samples.note_single_mapped_depset(family);
        samples.authored_counts[mapped] += 1;
        samples.authored_blocker_groups[mapped] += 1;
    }
    samples.cpp_owner = CppOwnerProgress {
        primary: 1,
        queued: 4,
        attempted: 3,
        closed: 1,
        open: 1,
        first_refusal: Some((28, CppOwnerPhase::FrozenAliases, "visit_limit")),
        first_function: None,
        #[cfg(feature = "native-probe-observer")]
        dynamic_runtime: None,
    };
    let mut output = String::new();
    samples.append(&mut output, std::iter::empty());
    let json: serde_json::Value = serde_json::from_str(&output).unwrap();
    let omissions = &json["slug_graph_omissions"];
    assert_eq!(
        omissions["cpp_owner"],
        serde_json::json!({
            "primary": 1, "queued": 4, "attempted": 3, "closed": 1, "open": 1,
            "first_refusal": {"ordinal": 28, "phase": "frozen_aliases", "reason": "visit_limit"},
        }),
    );
    assert_eq!(omissions["counts"]["file_depset_origin_unknown"], 3);
    assert_eq!(
        omissions["authored_blocker_groups"],
        serde_json::json!({"single": [1, 0, 0, 0, 0, 0, 7, 0], "mixed": 2})
    );
    assert_eq!(
        omissions["map_each_depset_only"],
        serde_json::json!({
            "by_family": {"CargoBuildScriptRun": 2, "A": 1, "B": 1, "C": 1}, "other": 2,
        })
    );

    let mut samples = OmissionSamples::default();
    samples.note(
        Omission::FieldRefusal,
        None,
        refusal_reason(GraphReceiptError::Limit(GraphReceiptLimit::Bytes)),
    );
    let mut output = String::new();
    samples.append(&mut output, std::iter::empty());
    assert_eq!(
        output,
        concat!(
            r#"{"slug_graph_omissions":{"version":1,"verb":"aquery","samples":[{"category":"field_receipt_refusal","#,
            r#""reason":"byte_limit","ordinal":null,"family":null}]}}"#,
            "\n",
        ),
    );

    let mut prerequisite = OmissionSamples::default();
    prerequisite.prerequisite_capture_refusal = Some(("settlement", "visit_limit"));
    prerequisite.prerequisite_capture_settlement = Some([42, 5_000, 43, 4_000]);
    output.clear();
    prerequisite.append(&mut output, std::iter::empty());
    let json: serde_json::Value = serde_json::from_str(&output).unwrap();
    let omissions = &json["slug_graph_omissions"];
    assert_eq!(omissions["prerequisite_capture_phase"], "settlement");
    assert_eq!(omissions["prerequisite_capture_refusal"], "visit_limit");
    assert_eq!(
        omissions["prerequisite_capture_settlement"],
        serde_json::json!([42, 5_000, 43, 4_000]),
    );
    assert_eq!(omissions["samples"], serde_json::json!([]));

    let mut prerequisite = OmissionSamples::default();
    prerequisite.prerequisite_capture_balances = Some([
        Some([42, 5_000]),
        Some([40, 4_000]),
        Some([8, 2_000]),
        Some([1, 700]),
    ]);
    output.clear();
    prerequisite.append(&mut output, std::iter::empty());
    let json: serde_json::Value = serde_json::from_str(&output).unwrap();
    assert_eq!(
        json["slug_graph_omissions"]["prerequisite_capture_balances"],
        serde_json::json!([[42, 5_000], [40, 4_000], [8, 2_000], [1, 700]]),
    );
}
