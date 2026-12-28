//! A whole configured owner's authored actions and their shared alias roots.
use std::cell::Cell;
use std::mem::size_of;
use std::sync::Arc;

use serde_json::Value;
use serde_json::json;
use slug_analysis_v2::{
    ConfiguredAction, ConfiguredActionOwnerContext, ConfiguredExecGroup, ConfiguredNodeResult,
    ConfiguredTargetKey, PlatformSemanticFact,
};
use slug_analysis_v2::starlark_rule::{
    ActionToolchainWitness, compact_configured_rule_owner_witness,
    observe_action_toolchain_context_with_files, observe_shared_action_toolchain_contexts_with_parent_work_and_files,
};
use slug_build_api_v2::{
    ActionOutputKind, AnalysisArtifact, ArtifactInputSource, ProviderIdentity, ProviderValue, RetainedArgCall,
    RetainedArgsInputs, RetainedArgsRecipe, RetainedCommandLineSegment, RetainedParamFileFormat,
    RetainedScalarValue, RetainedSpawnInvocation, RetainedVectorSource, SpawnExecutable, SymlinkTarget,
    SpawnSpec, FilesToRunProvider,
};
use slug_build_api_v2::analysis_value::owner_witness::{WitnessBudget, WitnessError, WitnessObservation, WitnessWriter};
use slug_build_api_v2::published_value::{
    AuthoredFileDepset, ClosedRecipeWorkspace, FunctionEvaluationOwner, FunctionOwnerDomain,
    PublishedNode, PublishedValueRef,
    closed_original_graph_with_file_depsets,
};
use slug_loading_v2::function_owner::{configured_callable_source_witness, write_configured_bzl_owner};

use super::{Producers, declared_artifact_coordinate};

const MAX_PROVIDERS: usize = 32;
const MAX_ACTIONS: usize = 16;
const MAX_ROOTS: usize = 256;
const TOOLCHAIN_WINDOW: (usize, usize) = (4_096, 256 << 10);
const VISITS: usize = 65_536;
const BYTES: usize = 8 << 20;

type Result<T = ()> = std::result::Result<T, WitnessError>;

#[derive(Clone, Copy)]
enum Blocker {
    ProviderOrigin,
    NativeProvider,
    Runfiles,
    Toolchain,
    ForeignAction,
    Invocation,
    Sibling,
    Depset,
    MappedSequence,
    Callable,
    File,
}

const BLOCKER_KEYS: [&str; 11] = [
    "provider_origin", "native_provider", "runfiles_support", "toolchain_payload", "foreign_action",
    "invocation", "sibling_kind", "unproved_depset", "mapped_sequence", "callable_origin", "file_identity",
];

#[derive(Default)]
struct Counts {
    blockers: [u16; BLOCKER_KEYS.len()],
    first: [Option<[usize; 3]>; BLOCKER_KEYS.len()],
    provider_kinds: [Option<&'static str>; MAX_PROVIDERS],
    action_kinds: [Option<&'static str>; MAX_ACTIONS],
    toolchains: [Option<(&'static str, ActionToolchainWitness, [usize; 2])>; MAX_ACTIONS],
    bound_toolchain_payload_misses: u16,
    providers: usize,
    actions: usize,
    calls: usize,
    mapped: usize,
    configured_callable: bool,
}

impl Counts {
    fn mark(&mut self, blocker: Blocker, site: [usize; 3]) {
        let index = blocker as usize;
        self.blockers[index] += 1;
        self.first[index].get_or_insert(site);
    }

    fn can_observe_graph_with_payload_misses(&self) -> bool {
        let toolchain = Blocker::Toolchain as usize;
        self.bound_toolchain_payload_misses != 0
            && self.blockers[toolchain] == self.bound_toolchain_payload_misses
            && self.blockers.iter().enumerate().all(|(index, &count)| index == toolchain || count == 0)
    }
}

fn prove_recipe_callable_owner(
    owner: &FunctionEvaluationOwner, budget: &mut WitnessBudget, scratch: usize,
) -> Result<[u8; 32]> {
    match owner.domain() {
        FunctionOwnerDomain::BzlLoad => {
            let mut wire = WitnessWriter::new(budget, b"slug-rust-authored-bzl-owner-v1")?;
            write_configured_bzl_owner(&mut wire, owner)?;
            Ok(wire.finish())
        }
        FunctionOwnerDomain::ConfiguredRule => {
            // Same enclosing controls as the already metered Toolchain
            // callable owner proof. The mixed graph's paid registry is held.
            const CONTROLS: usize = size_of::<WitnessBudget>()
                + 2 * size_of::<WitnessWriter<'static>>()
                + size_of::<slug_loading_v2::function_owner::BzlWitnessBudget>();
            let scratch = scratch.checked_sub(CONTROLS).ok_or(WitnessError::Limit)?;
            budget.charge(1, CONTROLS)?;
            compact_configured_rule_owner_witness(owner, budget, scratch)
        }
        FunctionOwnerDomain::ConfiguredAspect => Err(WitnessError::Unsupported),
    }
}

fn witness_error_name(error: WitnessError) -> &'static str {
    match error {
        WitnessError::Limit => "limit",
        WitnessError::Invalid => "invalid",
        WitnessError::Unsupported => "unprojected",
    }
}

/// Observe the retained operand graph of the first still-open ordinary mixed
/// recipe. Neither producer identity nor this graph supplies the per-call
/// File role joins needed to accept a complete recipe.
pub(super) fn observe_post_cpp_operands(
    ordinal: u32,
    action: &ConfiguredAction,
    producers: &Producers<'_>,
    budget: &mut WitnessBudget,
) -> (&'static str, &'static str, Option<&'static str>) {
    const SCRATCH: usize = 256 << 10;
    let stage = Cell::new("declaration");
    let kind = Cell::new(None);
    let proof = (|| {
        budget.charge(1, 0)?;
        let spawn = action.spawn_spec().ok_or(WitnessError::Invalid)?;
        let output = action.outputs().first().ok_or(WitnessError::Unsupported)?;
        let owner = action.context().owner().artifact_owner();
        if !producers.get(&(owner, output)).is_some_and(|row| {
            row.ordinal == ordinal && row.slot == 0 && std::ptr::eq(row.declaration, action)
        }) {
            return Err(WitnessError::Unsupported);
        }

        stage.set("operand_collection");
        // Count the covered roots before allocating. The second pass sees the
        // same immutable snapshots and preserves exact segment and call order.
        let mut count = 0;
        visit_mixed_operands(spawn, budget, |_| {
            count += 1;
            if count == MAX_ROOTS {
                return Err(WitnessError::Limit);
            }
            Ok(())
        })?;
        let bytes = (count + 1) * size_of::<AuthoredFileDepset<'_>>()
            + size_of::<Vec<AuthoredFileDepset<'_>>>();
        let scratch = SCRATCH.checked_sub(bytes).ok_or(WitnessError::Limit)?;
        budget.charge(1, bytes)?;
        let mut roots = Vec::new();
        roots.try_reserve_exact(count + 1).map_err(|_| WitnessError::Limit)?;
        if roots.capacity() != count + 1 {
            return Err(WitnessError::Limit);
        }
        visit_mixed_operands(spawn, budget, |operand| {
            roots.push(operand);
            Ok(())
        })?;
        roots.push(AuthoredFileDepset::SpawnInputs(spawn.inputs()));

        stage.set("workspace_setup");
        let mut workspace = ClosedRecipeWorkspace::new(budget, 512, 512, scratch)?;
        stage.set("operand_graph");
        workspace.prove_observed(
            &[],
            &roots,
            |file, budget| {
                budget.charge(1, 0)?;
                match file {
                    AnalysisArtifact::Source(_) => Ok(()),
                    AnalysisArtifact::Derived { .. }
                        if declared_artifact_coordinate(producers, file).is_some() => Ok(()),
                    _ => {
                        stage.set("file_producer");
                        Err(WitnessError::Unsupported)
                    }
                }
            },
            |owner, budget| {
                let result = (|| {
                    let mut wire = WitnessWriter::new(budget, b"slug-rust-authored-bzl-owner-v1")?;
                    write_configured_bzl_owner(&mut wire, owner)?;
                    Ok(wire.finish())
                })();
                if result.is_err() {
                    stage.set("callback_owner");
                }
                result
            },
            |source, budget| {
                let result = configured_callable_source_witness(source, budget);
                if result.is_err() {
                    stage.set("callback_source");
                }
                result
            },
            &mut |event| {
                match event {
                    WitnessObservation::OriginalBodyRefusal { kind: body_kind, .. } => {
                        if stage.get() != "frozen_original" {
                            kind.set(Some(body_kind));
                        }
                    }
                    WitnessObservation::OriginalRefusal(refusal) => {
                        stage.set("frozen_original");
                        kind.set(Some(refusal.site));
                    }
                    _ => {}
                }
            },
        )
    })();
    match proof {
        Ok(_) => ("unjoined_file_roles", "body_observed", None),
        Err(error) => (stage.get(), witness_error_name(error), kind.get()),
    }
}

fn visit_mixed_operands<'a>(
    spawn: &'a SpawnSpec,
    budget: &mut WitnessBudget,
    mut visit: impl FnMut(AuthoredFileDepset<'a>) -> Result,
) -> Result {
    for segment in spawn.command_line().segments() {
        budget.charge(1, 0)?;
        let RetainedCommandLineSegment::ArgsSnapshot(snapshot) = segment else {
            continue;
        };
        for call in snapshot.recipe().calls() {
            budget.charge(1, 0)?;
            let source = match call {
                RetainedArgCall::Scalar(_) => continue,
                RetainedArgCall::AddAll(vector) | RetainedArgCall::AddJoined(vector) => vector.source(),
            };
            match source {
                RetainedVectorSource::EvaluatorFileDepset(_) => visit(AuthoredFileDepset::Evaluator(source))?,
                RetainedVectorSource::Mapped {
                    inputs: RetainedArgsInputs::Sequence(_) | RetainedArgsInputs::PublishedDepset(_), ..
                } => visit(AuthoredFileDepset::MappedCall(call))?,
                RetainedVectorSource::Sequence(_) => {}
                _ => return Err(WitnessError::Unsupported),
            }
        }
    }
    Ok(())
}

/// Refusals name the first exact site in each class. Provider sites use
/// [provider rank, 0, 0], action sites [local action, segment, call].
/// No payload, label, arg, or file path is emitted in the report.
pub(super) fn inspect(
    owner: &ConfiguredNodeResult,
    first_ordinal: usize,
    rustc_ordinal: usize,
    declarations: &[u8; 32],
    producers: &Producers<'_>,
) -> Value {
    let mut budget = WitnessBudget::new(VISITS, BYTES);
    let mut counts = Counts::default();
    let mut phase = "owner_shape";
    let mut recipe_graph = None;
    let proof = (|| {
        let owner_key = owner.configured_target_key().ok_or(WitnessError::Invalid)?;
        if owner.actions().len() > MAX_ACTIONS || owner.providers().len() > MAX_PROVIDERS {
            return Err(WitnessError::Limit);
        }
        let mut roots = Roots::reserve(&mut budget)?;
        budget.charge(1, std::mem::size_of_val(&counts.toolchains))?;
        let mut writer = WitnessWriter::new(&mut budget, b"slug-rust-authored-owner-v2")?;
        writer.bytes(declarations)?;
        writer.count(first_ordinal)?;
        configured_key(&mut writer, owner_key)?;
        write_providers(owner, &mut roots, &mut counts, &mut writer)?;
        writer.count(owner.actions().len())?;
        observe_shared_toolchains(
            owner, owner_key, first_ordinal, rustc_ordinal, producers, &mut counts, writer.budget(),
        )?;
        for (local, action) in owner.actions().iter().enumerate() {
            writer.budget().charge(1, 0)?;
            counts.action_kinds[local] = Some(action_kind(action));
            counts.actions += 1;
            let ordinal = first_ordinal.checked_add(local).ok_or(WitnessError::Limit)?;
            let mut action_writer = ActionWriter {
                roots: &mut roots,
                counts: &mut counts,
                writer: &mut writer,
                producers,
                site: [local, 0, 0],
            };
            action_writer.action(action, owner_key, ordinal)?;
        }
        let shape = writer.finish();
        let partial = counts.blockers.iter().any(|&count| count != 0);
        if partial && !counts.can_observe_graph_with_payload_misses() {
            return Err(WitnessError::Unsupported);
        }
        if !partial {
            phase = "owner_alias_graph";
        }
        let graph_entry = budget.remaining();
        let verify_file = |file: &AnalysisArtifact, budget: &mut WitnessBudget| {
            budget.charge(1, 0)?;
            match file {
                AnalysisArtifact::Source(_) => Ok(()),
                AnalysisArtifact::Derived { .. } if declared_artifact_coordinate(producers, file).is_some() => Ok(()),
                _ => Err(WitnessError::Unsupported),
            }
        };
        let graph = if counts.configured_callable {
            // Roots and owner controls stay live during the joint graph. The
            // configured callable may borrow only the remaining workspace.
            let root_bytes = roots.originals.capacity() * size_of::<&PublishedValueRef>()
                + roots.file_roots.capacity() * size_of::<AuthoredFileDepset<'_>>()
                + size_of::<Roots<'_>>() + size_of::<Counts>();
            let scratch = (256usize << 10).checked_sub(root_bytes).ok_or(WitnessError::Limit)?;
            let mut workspace = ClosedRecipeWorkspace::new(&mut budget, 512, 512, scratch)?;
            workspace.prove_observed_with_configured_callables(
                &roots.originals, &roots.file_roots,
                verify_file,
                prove_recipe_callable_owner, configured_callable_source_witness,
                &mut |_| {},
            )
        } else {
            closed_original_graph_with_file_depsets(
                &roots.originals,
                &roots.file_roots,
                verify_file,
                &mut budget,
                512,
                512,
                256 << 10,
                |owner, budget| {
                    let mut writer = WitnessWriter::new(budget, b"slug-rust-authored-bzl-owner-v1")?;
                    write_configured_bzl_owner(&mut writer, owner)?;
                    Ok(writer.finish())
                },
                configured_callable_source_witness,
            )
        };
        if partial {
            let left = budget.remaining();
            recipe_graph = Some((
                graph.err(),
                [graph_entry.0 - left.0, graph_entry.1 - left.1],
                [roots.originals.len(), roots.file_roots.len()],
            ));
            // This observation has no toolchain payload authority. Keep the old
            // owner-shape refusal even if the alias graph projects successfully.
            return Err(WitnessError::Unsupported);
        }
        let graph = graph?;
        phase = "owner_finish";
        let mut writer = WitnessWriter::new(&mut budget, b"slug-rust-authored-owner-complete-v1")?;
        writer.bytes(&shape)?;
        writer.bytes(&graph)?;
        Ok(writer.finish())
    })();
    let result = match proof {
        Ok(digest) => json!({"status": "closed", "sha256": hex::encode(digest)}),
        Err(error) => json!({"status": "refused", "phase": phase, "reason": witness_error_name(error)}),
    };
    json!({
        "result": result, "first_ordinal": first_ordinal, "rustc_ordinal": rustc_ordinal,
        "scope": "retained_owner_publication", "declarations_sha256": hex::encode(declarations),
        "configured_callable": counts.configured_callable,
        "visited": [counts.providers, counts.actions, counts.calls, counts.mapped],
        "actions": &counts.action_kinds[..counts.actions],
        "providers": &counts.provider_kinds[..counts.providers],
        "recipe_graph": recipe_graph.map(|(error, spent, roots)| json!({
            "status": if error.is_none() { "projected" } else { "refused" },
            "reason": error.map(witness_error_name), "spent": spent, "roots": roots,
        })),
        "toolchains": counts.toolchains.iter().enumerate().filter_map(|(local, row)| {
            let (group, row, spent) = row.as_ref()?;
            Some(json!({
                "action": local,
                "group": group,
                "rows": row.rows,
                "visited_selected": row.visited_selected,
                "metadata_sha256": row.metadata().map(hex::encode),
                "payload_roots_bound": row.payload_roots_bound(),
                "payload": row.payload.map_or_else(witness_error_name, |_| "closed"),
                "phase": row.payload_phase,
                "phase_entry": row.payload_entry,
                "original_refusal": row.original_refusal.map(|refusal| (
                    refusal.site, refusal.available, refusal.requested,
                    refusal.prefix_progress.map(|progress| (
                        progress.next_row, progress.requested_row, progress.materialized,
                    )),
                )),
                "first_unproved": row.first_unproved,
                "spent": spent,
            }))
        }).collect::<Vec<_>>(),
        "blockers": BLOCKER_KEYS.into_iter().zip(counts.blockers).zip(counts.first)
            .filter_map(|((name, count), site)| site.map(|site| json!([name, count, site])))
            .collect::<Vec<_>>(),
        "spent": [VISITS - budget.remaining().0, BYTES - budget.remaining().1],
    })
}

#[cfg(test)]
#[test]
fn owner_alias_graph_observation_requires_every_toolchain_root_and_no_other_blocker() {
    let mut counts = Counts::default();
    assert!(!counts.can_observe_graph_with_payload_misses());
    counts.mark(Blocker::Toolchain, [0, 0, 0]);
    counts.mark(Blocker::Toolchain, [1, 0, 0]);
    counts.bound_toolchain_payload_misses = 1;
    assert!(!counts.can_observe_graph_with_payload_misses());
    counts.bound_toolchain_payload_misses += 1;
    assert!(counts.can_observe_graph_with_payload_misses());
    counts.mark(Blocker::ForeignAction, [1, 0, 0]);
    assert!(!counts.can_observe_graph_with_payload_misses());
}

struct Roots<'a> {
    originals: Vec<&'a PublishedValueRef>,
    file_roots: Vec<AuthoredFileDepset<'a>>,
}

impl<'a> Roots<'a> {
    fn reserve(budget: &mut WitnessBudget) -> Result<Self> {
        budget.charge(1, MAX_ROOTS * (
            size_of::<&PublishedValueRef>() + size_of::<AuthoredFileDepset<'_>>()
        ))?;
        let mut originals = Vec::new();
        let mut file_roots = Vec::new();
        originals.try_reserve_exact(MAX_ROOTS).map_err(|_| WitnessError::Limit)?;
        file_roots.try_reserve_exact(MAX_ROOTS).map_err(|_| WitnessError::Limit)?;
        if originals.capacity() != MAX_ROOTS || file_roots.capacity() != MAX_ROOTS {
            return Err(WitnessError::Limit);
        }
        Ok(Self { originals, file_roots })
    }

    fn original(&mut self, writer: &mut WitnessWriter<'_>, root: &'a PublishedValueRef) -> Result {
        if self.originals.len() == MAX_ROOTS {
            return Err(WitnessError::Limit);
        }
        writer.count(self.originals.len())?;
        self.originals.push(root);
        Ok(())
    }

    fn file(&mut self, writer: &mut WitnessWriter<'_>, root: AuthoredFileDepset<'a>) -> Result {
        if self.file_roots.len() == MAX_ROOTS {
            return Err(WitnessError::Limit);
        }
        writer.count(self.file_roots.len())?;
        self.file_roots.push(root);
        Ok(())
    }
}

fn provider_key(identity: &ProviderIdentity) -> (u8, &str, &str) {
    match identity.user_id() {
        Some(id) => (1, id.source_label(), id.exported_name()),
        None => (0, "", identity.name()),
    }
}

fn action_kind(action: &ConfiguredAction) -> &'static str {
    if let Some(spawn) = action.spawn_spec() {
        match spawn.mnemonic() {
            "Rustc" => "rustc",
            "RustcMetadata" => "rustc_metadata",
            _ => "spawn",
        }
    } else if action.symlink_spec().is_some() {
        "symlink"
    } else if action.args_write_spec().is_some() {
        "args_write"
    } else {
        match action.kind() {
            slug_build_api_v2::ActionKind::Write { .. } => "file_write",
            slug_build_api_v2::ActionKind::SolibSymlink => "solib_symlink",
            slug_build_api_v2::ActionKind::CppCompile => "cpp_compile",
            slug_build_api_v2::ActionKind::RepoMappingManifest => "repo_mapping_manifest",
            slug_build_api_v2::ActionKind::SourceSymlinkManifest => "source_symlink_manifest",
            slug_build_api_v2::ActionKind::SymlinkTree => "symlink_tree",
            slug_build_api_v2::ActionKind::RunfilesTree => "runfiles_tree",
            _ => "other",
        }
    }
}

fn provider_kind(identity: &ProviderIdentity) -> &'static str {
    match provider_key(identity) {
        (0, _, "DefaultInfo") => "default_info",
        (0, _, "OutputGroupInfo") => "output_groups",
        (0, _, "InstrumentedFilesInfo") => "instrumentation",
        (1, "@@rules_rust+//rust/private:providers.bzl", "CrateInfo") => "crate_info",
        (1, "@@rules_rust+//rust/private:providers.bzl", "DepInfo") => "dep_info",
        (0, _, "CcInfo") | (1, "@@rules_cc+//cc/private:cc_info.bzl", "CcInfo") => "cc_info",
        _ => "other",
    }
}

fn write_providers<'a>(
    owner: &'a ConfiguredNodeResult,
    roots: &mut Roots<'a>,
    counts: &mut Counts,
    writer: &mut WitnessWriter<'_>,
) -> Result {
    writer.count(owner.providers().len())?;
    writer.budget().charge(1, size_of::<[Option<(&ProviderIdentity, &ProviderValue)>; MAX_PROVIDERS]>())?;
    let mut canon: [Option<(&ProviderIdentity, &ProviderValue)>; MAX_PROVIDERS] =
        [None; MAX_PROVIDERS];
    let mut len = 0;
    for (identity, provider) in owner.providers().iter() {
        let key = provider_key(identity);
        if key.1.len() > 4096 || key.2.len() > 4096 {
            return Err(WitnessError::Limit);
        }
        let mut at = len;
        while at > 0 {
            let (previous, _) = canon[at - 1].ok_or(WitnessError::Invalid)?;
            let previous = provider_key(previous);
            // Bound each real comparison, including equal text prefixes.
            writer.budget().charge(1 + (key.1.len() + key.2.len()).div_ceil(64), 0)?;
            if previous < key {
                break;
            }
            if previous == key {
                return Err(WitnessError::Invalid);
            }
            canon[at] = canon[at - 1];
            at -= 1;
        }
        canon[at] = Some((identity, provider));
        len += 1;
    }
    for (rank, row) in canon[..len].iter().enumerate() {
        let (identity, provider) = (*row).ok_or(WitnessError::Invalid)?;
        counts.provider_kinds[rank] = Some(provider_kind(identity));
        counts.providers += 1;
        let (tag, source, name) = provider_key(identity);
        writer.tag(tag)?;
        writer.text(source)?;
        writer.text(name)?;
        let site = [rank, 0, 0];
        match provider {
            ProviderValue::DefaultInfo(info) if identity.is_builtin("DefaultInfo") => {
                writer.tag(0)?;
                if info.files_to_run().support.is_some()
                    || !info.default_runfiles().is_empty() || !info.data_runfiles().is_empty()
                {
                    counts.mark(Blocker::Runfiles, site);
                }
                roots.file(writer, AuthoredFileDepset::DefaultInfo(info))?;
            }
            ProviderValue::OutputGroupInfo(groups) if identity.is_builtin("OutputGroupInfo") => {
                writer.tag(1)?;
                roots.file(writer, AuthoredFileDepset::OutputGroups(groups))?;
            }
            ProviderValue::Occurrence(provider) => {
                writer.tag(2)?;
                if let Some(origin) = provider.original_origin()
                    && matches!(origin.node(), PublishedNode::Provider(row) if row.identity.as_ref() == identity)
                {
                    roots.original(writer, origin)?;
                } else {
                    counts.mark(Blocker::ProviderOrigin, site);
                }
            }
            _ => counts.mark(Blocker::NativeProvider, site),
        }
    }
    Ok(())
}

fn exact_producer_output(
    producers: &Producers<'_>,
    owner: &slug_build_api_v2::AnalysisConfiguredTargetKey,
    action: &ConfiguredAction,
    ordinal: usize,
    output: &slug_build_api_v2::ActionOutput,
    slot: usize,
) -> bool {
    producers.get(&(owner.clone(), output)).is_some_and(|producer| {
        producer.ordinal as usize == ordinal && producer.slot as usize == slot
            && std::ptr::eq(producer.declaration, action)
    })
}

/// The retained provider proves the File occurrence. Generated Files must
/// also resolve to an exact cooutput in this declaration catalog.
fn verify_toolchain_payload_file(
    producers: &Producers<'_>,
    file: &AnalysisArtifact,
    budget: &mut WitnessBudget,
) -> Result {
    match file {
        AnalysisArtifact::Source(_) => budget.charge(1, 0),
        AnalysisArtifact::Derived { owner, output }
            if matches!(output.kind(), ActionOutputKind::File | ActionOutputKind::Symlink) =>
        {
            budget.charge(2 + output.path().len().div_ceil(64), 0)?;
            let producer = producers.get(&(owner.clone(), output)).ok_or(WitnessError::Unsupported)?;
            super::rustc_contributors::output_coordinate(producer, output)
                .map(|_| ())
                .map_err(|_| WitnessError::Unsupported)
        }
        _ => Err(WitnessError::Unsupported),
    }
}

#[test]
fn toolchain_payload_file_requires_exact_declared_cooutput_without_spawn_input() {
    use slug_analysis_v2::ConfigurationKey;
    use slug_build_api_v2::{ActionKind, ActionOutput, ActionSpec, ProviderCollection, RunfilesPackageDepset};
    use slug_identity_v2::CanonicalLabel;

    let root = crate::runtime::configured_output::test_root();
    let configuration = ConfigurationKey::from_slug(root.configuration().clone());
    let key = |label| ConfiguredTargetKey::new(CanonicalLabel::parse(label).unwrap(), configuration.clone());
    let owner = key("@@//sdk:toolchain");
    let output = ActionOutput::new(root, "sdk/lib.rlib", ActionOutputKind::File);
    let context = ConfiguredActionOwnerContext::unresolved_default(owner.clone()).unwrap();
    let node = ConfiguredNodeResult::new_rule(
        owner.clone(), ProviderCollection::from_values(Vec::new(), false).unwrap(),
        None, RunfilesPackageDepset::empty(),
    ).with_action_specs(vec![ActionSpec::new(
        ActionKind::Write { content: "lib".into(), is_executable: false }, "FileWrite", vec![output.clone()],
    )], vec![Arc::new(context)]).unwrap();
    let declaration = &node.actions()[0];
    let actual = AnalysisArtifact::Derived { owner: owner.artifact_owner(), output: output.clone() };
    let foreign = AnalysisArtifact::Derived { owner: key("@@//sdk:foreign").artifact_owner(), output };
    assert_eq!(actual.path(), foreign.path());
    let mut producers = Producers::new();
    let check = |catalog: &Producers<'_>, file| {
        verify_toolchain_payload_file(catalog, file, &mut WitnessBudget::new(256, 0))
    };
    let source = AnalysisArtifact::Source(CanonicalLabel::parse("@@//sdk:lib.rs").unwrap());
    assert_eq!(check(&producers, &source), Ok(()));
    assert_eq!(check(&producers, &actual), Err(WitnessError::Unsupported));
    let declared = &declaration.outputs()[0];
    let row = |slot| super::Producer { declaration, ordinal: 37, slot };
    producers.insert((owner.artifact_owner(), declared), row(1));
    assert_eq!(check(&producers, &actual), Err(WitnessError::Unsupported));
    producers.insert((owner.artifact_owner(), declared), row(0));
    assert_eq!(check(&producers, &actual), Ok(()));
    assert_eq!(check(&producers, &foreign), Err(WitnessError::Unsupported));
}

fn observe_shared_toolchains(
    owner: &ConfiguredNodeResult,
    owner_key: &ConfiguredTargetKey,
    first_ordinal: usize,
    rustc_ordinal: usize,
    producers: &Producers<'_>,
    counts: &mut Counts,
    budget: &mut WitnessBudget,
) -> Result {
    let [rustc, symlink] = owner.actions() else { return Ok(()) };
    let first = rustc.context();
    let second = symlink.context();
    let (Some(first_toolchain), Some(second_toolchain)) = (first.toolchain(), second.toolchain())
    else { return Ok(()) };
    let (work, bytes) = budget.remaining();
    if rustc_ordinal != first_ordinal
        || !rustc.spawn_spec().is_some_and(|spawn| spawn.mnemonic() == "Rustc")
        || symlink.symlink_spec().is_none()
        || first.owner() != owner_key
        || second.owner() != owner_key
        || first.exec_group() != &ConfiguredExecGroup::Default
        || second.exec_group() != &ConfiguredExecGroup::Default
        || !Arc::ptr_eq(first_toolchain, second_toolchain)
        || TOOLCHAIN_WINDOW.0 > work / 2
        || TOOLCHAIN_WINDOW.1 > bytes / 2
    {
        return Ok(());
    }

    let artifact_owner = owner_key.artifact_owner();
    for (local, action) in [rustc, symlink].into_iter().enumerate() {
        let ordinal = first_ordinal.checked_add(local).ok_or(WitnessError::Limit)?;
        if action.outputs().is_empty() {
            return Ok(());
        }
        for (slot, output) in action.outputs().iter().enumerate() {
            budget.charge(1, 0)?;
            if !exact_producer_output(producers, &artifact_owner, action, ordinal, output, slot) {
                return Ok(());
            }
        }
    }
    if let Some(observed) = observe_shared_action_toolchain_contexts_with_parent_work_and_files(
        [first_toolchain, second_toolchain], TOOLCHAIN_WINDOW, budget,
        |file, budget| verify_toolchain_payload_file(producers, file, budget),
    )? {
        for (local, (witness, spent)) in observed.into_iter().enumerate() {
            counts.toolchains[local] = Some(("default", witness, spent));
        }
    }
    Ok(())
}

struct ActionWriter<'a, 'r, 'b, 'p, 'g> {
    roots: &'r mut Roots<'a>,
    counts: &'r mut Counts,
    writer: &'r mut WitnessWriter<'b>,
    producers: &'p Producers<'g>,
    site: [usize; 3],
}

impl<'a> ActionWriter<'a, '_, '_, '_, '_> {
    fn refusal(&mut self, reason: Blocker) {
        self.counts.mark(reason, self.site);
    }

    fn action(&mut self, action: &'a ConfiguredAction, owner: &ConfiguredTargetKey, ordinal: usize) -> Result {
        let mut producer_bound = action.context().owner() == owner;
        if !producer_bound {
            self.refusal(Blocker::ForeignAction);
        }
        self.context(action.context())?;
        self.writer.text(action.mnemonic())?;
        optional_text(self.writer, action.exec_group())?;
        pairs(self.writer, action.exec_properties().iter().map(|(k, v)| (k.as_str(), v.as_str())))?;
        self.writer.count(action.outputs().len())?;
        let paired = self.counts.toolchains[self.site[0]].is_some();
        let artifact_owner = owner.artifact_owner();
        for (slot, output) in action.outputs().iter().enumerate() {
            if !paired {
                self.writer.budget().charge(1, 0)?;
                if !exact_producer_output(self.producers, &artifact_owner, action, ordinal, output, slot) {
                    producer_bound = false;
                    self.refusal(Blocker::ForeignAction);
                }
            }
            self.writer.count(slot)?;
        }
        if producer_bound {
            self.toolchain(action.context())?;
        }
        if let Some(spawn) = action.spawn_spec() {
            self.writer.tag(0)?;
            optional_text(self.writer, spawn.progress_message())?;
            match spawn.invocation() {
                RetainedSpawnInvocation::Executable(SpawnExecutable::Path(_)) => {
                    // The public path text omits HostPathFlavor.
                    self.refusal(Blocker::Invocation);
                }
                RetainedSpawnInvocation::Executable(SpawnExecutable::Artifact(file)) => {
                    self.writer.tag(1)?;
                    self.file(file)?;
                }
                RetainedSpawnInvocation::Executable(SpawnExecutable::FilesToRun(files)) => {
                    self.writer.tag(2)?;
                    let root = if files.support.is_none() {
                        AuthoredFileDepset::FilesToRun(files)
                    } else if self.supported_invocation(spawn, files)? {
                        AuthoredFileDepset::SupportedInvocation(files)
                    } else {
                        self.refusal(Blocker::Invocation);
                        AuthoredFileDepset::FilesToRun(files)
                    };
                    self.roots.file(self.writer, root)?;
                }
                RetainedSpawnInvocation::Shell { shell_executable, command, pad_dollar_zero } => {
                    self.writer.tag(3)?;
                    self.writer.text(shell_executable)?;
                    self.writer.text(command)?;
                    self.writer.tag(u8::from(*pad_dollar_zero))?;
                }
            }
            self.writer.tag(u8::from(spawn.unused_inputs_list().is_some()))?;
            if let Some(file) = spawn.unused_inputs_list() {
                self.file(file)?;
            }
            pairs(self.writer, spawn.environment().declared_fixed())?;
            pairs(self.writer, spawn.environment().fixed().iter())?;
            let inherited = spawn.environment().inherited().iter();
            self.writer.count(inherited.len())?;
            for name in inherited {
                self.writer.text(name)?;
            }
            pairs(self.writer, spawn.execution_requirements().iter())?;
            self.writer.tag(u8::from(spawn.resource_set().is_some()))?;
            if let Some(resource) = spawn.resource_set() {
                self.callable(resource.published_callable())?;
            }
            for inputs in [spawn.inputs(), spawn.tools()] {
                for input in inputs.sources() {
                    self.writer.budget().charge(1, 0)?;
                    if matches!(input, ArtifactInputSource::FilesToRun(files) if files.support.is_some()) {
                        self.refusal(Blocker::Runfiles);
                    }
                }
                self.roots.file(self.writer, AuthoredFileDepset::SpawnInputs(inputs))?;
            }

            self.writer.count(spawn.command_line().segments().len())?;
            for (index, segment) in spawn.command_line().segments().iter().enumerate() {
                self.site[1] = index;
                self.site[2] = 0;
                match segment {
                    RetainedCommandLineSegment::LiteralRun(words) => {
                        self.writer.tag(0)?;
                        self.writer.count(words.len())?;
                        for word in words.iter() {
                            self.writer.text(word)?;
                        }
                    }
                    RetainedCommandLineSegment::ArgsSnapshot(snapshot) => {
                        self.writer.tag(1)?;
                        self.writer.tag(u8::from(snapshot.param_file().is_some()))?;
                        if let Some(policy) = snapshot.param_file() {
                            self.writer.text(policy.flag_format())?;
                            self.writer.tag(u8::from(policy.use_always()))?;
                        }
                        self.recipe(snapshot.recipe())?;
                    }
                }
            }
        } else if let Some(write) = action.args_write_spec() {
            self.writer.tag(1)?;
            self.writer.tag(u8::from(write.is_executable()))?;
            pairs(self.writer, write.execution_requirements().iter())?;
            self.recipe(write.recipe())?;
        } else if let Some(link) = action.symlink_spec() {
            self.writer.tag(2)?;
            optional_text(self.writer, link.progress_message())?;
            match link.target() {
                SymlinkTarget::Artifact { input, require_executable, use_exec_root_for_source } => {
                    self.writer.tag(0)?;
                    self.writer.tag(u8::from(*require_executable) | (u8::from(*use_exec_root_for_source) << 1))?;
                    self.file(input)?;
                }
                SymlinkTarget::AbsolutePath { .. } => self.refusal(Blocker::Sibling),
            }
        } else {
            self.refusal(Blocker::Sibling);
        }
        Ok(())
    }

    fn supported_invocation(&mut self, spawn: &SpawnSpec, files: &FilesToRunProvider) -> Result<bool> {
        use slug_query_v2::receipt::{GraphReceiptError, GraphReceiptLimit};
        use super::super::action_prerequisites::runfiles;

        let support = files.support.as_ref().ok_or(WitnessError::Invalid)?;
        let producers = self.producers;
        let resolve = |file: &AnalysisArtifact| {
            let AnalysisArtifact::Derived { owner, output } = file else {
                return None;
            };
            producers.get(&(owner.clone(), output)).map(|row| row.declaration)
        };

        for file in [&support.tree, &support.input_manifest]
            .into_iter()
            .chain(support.manifest.iter())
            .chain(support.repo_mapping_manifest.iter())
            .chain(files.executable())
        {
            let AnalysisArtifact::Derived { output, .. } = file else {
                return Ok(false);
            };
            self.writer.budget().charge(2 + output.path().len(), 0)?;
        }
        let Some(tree) = resolve(&support.tree) else {
            return Ok(false);
        };
        if runfiles::validate_support(
            tree,
            support,
            |artifact| resolve(artifact).ok_or_else(|| Arc::from("invocation support producer")),
            Arc::ptr_eq,
        ).is_err() {
            return Ok(false);
        }
        const DECLARATION: GraphReceiptError = GraphReceiptError::Unsupported("invocation support declaration");
        match runfiles::validate_providers_charged(
            spawn,
            |artifact| resolve(artifact).ok_or(DECLARATION),
            |_, work, bytes| self.writer.budget().charge(work, bytes)
                .map_err(|_| GraphReceiptError::Limit(GraphReceiptLimit::Visits)),
            &mut [0; 2],
        ) {
            Ok(()) => Ok(files.executable().is_some_and(|file| resolve(file).is_some())),
            Err(GraphReceiptError::Limit(_)) => Err(WitnessError::Limit),
            Err(_) => Ok(false),
        }
    }

    fn context(&mut self, context: &ConfiguredActionOwnerContext) -> Result {
        configured_key(self.writer, context.owner())?;
        match context.exec_group() {
            ConfiguredExecGroup::Default => self.writer.tag(0)?,
            ConfiguredExecGroup::Named(name) => {
                self.writer.tag(1)?;
                self.writer.text(name)?;
            }
            ConfiguredExecGroup::Automatic(label) => {
                self.writer.tag(2)?;
                self.writer.label(label)?;
            }
        }
        self.writer.tag(u8::from(context.execution_platform().is_some()))?;
        if let Some(platform) = context.execution_platform() {
            configured_key(self.writer, platform)?;
        }
        platform_fact(self.writer, context.platform_fact())?;
        platform_fact(self.writer, context.raw_platform_fact())?;
        self.writer.count(context.platform_constraints().len())?;
        for constraint in context.platform_constraints() {
            configured_key(self.writer, constraint.constraint_value())?;
            configured_key(self.writer, constraint.constraint_setting())?;
            self.writer.tag(u8::from(constraint.default_constraint_value().is_some()))?;
            if let Some(default) = constraint.default_constraint_value() {
                self.writer.label(default)?;
            }
        }
        let slug_analysis_v2::ConfiguredActionAspectProvenance::Absent = context.aspect();
        self.writer.tag(0)
    }

    fn toolchain(&mut self, action: &ConfiguredActionOwnerContext) -> Result {
        let toolchain = action.toolchain();
        self.writer.tag(u8::from(toolchain.is_some()))?;
        let Some(toolchain) = toolchain else { return Ok(()) };
        let local = self.site[0];
        if self.counts.toolchains[local].is_none() {
            let (work, bytes) = self.writer.budget().remaining();
            let offered = (work.min(TOOLCHAIN_WINDOW.0), bytes.min(TOOLCHAIN_WINDOW.1));
            let mut budget = WitnessBudget::new(offered.0, offered.1);
            let witness = observe_action_toolchain_context_with_files(
                toolchain, &mut budget,
                |file, budget| verify_toolchain_payload_file(self.producers, file, budget),
            );
            let left = budget.remaining();
            let spent = [offered.0 - left.0, offered.1 - left.1];
            self.writer.budget().charge(spent[0], spent[1])?;
            let group = match action.exec_group() {
                ConfiguredExecGroup::Default => "default",
                ConfiguredExecGroup::Named(_) => "named",
                ConfiguredExecGroup::Automatic(_) => "automatic",
            };
            self.counts.toolchains[local] = Some((group, witness, spent));
        }
        let (_, witness, _) = self.counts.toolchains[local].as_ref().ok_or(WitnessError::Invalid)?;
        if let (Some(metadata), Ok(payload)) = (witness.metadata(), &witness.payload) {
            self.writer.bytes(&metadata)?;
            self.writer.bytes(payload)?;
        } else {
            if witness.payload_roots_bound()
                && matches!(witness.payload, Err(WitnessError::Limit | WitnessError::Unsupported))
            {
                self.counts.bound_toolchain_payload_misses += 1;
            }
            self.refusal(Blocker::Toolchain);
        }
        Ok(())
    }

    fn file(&mut self, file: &AnalysisArtifact) -> Result {
        match file {
            AnalysisArtifact::Source(label) => {
                self.writer.tag(0)?;
                self.writer.label(label)
            }
            AnalysisArtifact::Derived { .. } => {
                self.writer.budget().charge(1, 0)?;
                if let Some((action, output)) = declared_artifact_coordinate(self.producers, file) {
                    self.writer.tag(1)?;
                    self.writer.count(action as usize)?;
                    return self.writer.count(output as usize);
                }
                self.refusal(Blocker::File);
                Ok(())
            }
            _ => {
                self.refusal(Blocker::File);
                Ok(())
            }
        }
    }

    fn scalar(&mut self, value: &RetainedScalarValue) -> Result {
        match value {
            RetainedScalarValue::String(value) => {
                self.writer.tag(0)?;
                self.writer.text(value)
            }
            RetainedScalarValue::Integer(value) => {
                self.writer.tag(1)?;
                self.writer.text(value)
            }
            RetainedScalarValue::Artifact(file) => {
                self.writer.tag(2)?;
                self.file(file)
            }
        }
    }

    fn admit_callable(&mut self, callable: &PublishedValueRef) {
        let accepted = callable.original_slot().is_some() && match callable.node() {
            PublishedNode::Function(function) => match function.symbol.owner().domain() {
                FunctionOwnerDomain::BzlLoad => true,
                FunctionOwnerDomain::ConfiguredRule => {
                    self.counts.configured_callable = true;
                    true
                }
                FunctionOwnerDomain::ConfiguredAspect => false,
            },
            _ => false,
        };
        if !accepted {
            self.refusal(Blocker::Callable);
        }
    }

    fn callable(&mut self, callable: &'a PublishedValueRef) -> Result {
        self.admit_callable(callable);
        self.roots.original(self.writer, callable)
    }

    fn recipe(&mut self, recipe: &'a RetainedArgsRecipe) -> Result {
        self.writer.tag(match recipe.write_format() {
            RetainedParamFileFormat::Shell => 0,
            RetainedParamFileFormat::Multiline => 1,
            RetainedParamFileFormat::FlagPerLine => 2,
            RetainedParamFileFormat::Gcc => 3,
        })?;
        self.writer.count(recipe.calls().len())?;
        for (index, call) in recipe.calls().iter().enumerate() {
            self.site[2] = index;
            self.counts.calls += 1;
            let vector = match call {
                RetainedArgCall::Scalar(scalar) => {
                    self.writer.tag(0)?;
                    let (name, value, format) = scalar.authored_parts();
                    optional_text(self.writer, name)?;
                    self.scalar(value)?;
                    optional_text(self.writer, format)?;
                    continue;
                }
                RetainedArgCall::AddAll(vector) => {
                    self.writer.tag(1)?;
                    vector
                }
                RetainedArgCall::AddJoined(vector) => {
                    self.writer.tag(2)?;
                    vector
                }
            };
            if let RetainedVectorSource::Mapped { inputs, mapper, .. } = vector.source() {
                self.counts.mapped += 1;
                self.writer.tag(0)?;
                self.admit_callable(mapper.published_callable());
                if let RetainedArgsInputs::Sequence(values) = inputs {
                    self.writer.budget().charge(values.len(), 0)?;
                    if values.iter().any(|value| !admitted_sequence_member(value)) {
                        self.refusal(Blocker::MappedSequence);
                    }
                }
                self.roots.file(self.writer, AuthoredFileDepset::MappedCall(call))?;
                continue;
            }
            let options = vector.options();
            for opt in [
                &options.arg_name, &options.format_each, &options.before_each,
                &options.join_with, &options.format_joined, &options.terminate_with,
            ] {
                optional_text(self.writer, opt.as_deref())?;
            }
            self.writer.tag(u8::from(options.omit_if_empty) | (u8::from(options.uniquify) << 1)
                | (u8::from(options.expand_directories) << 2))?;
            match vector.source() {
                RetainedVectorSource::Sequence(items) => {
                    self.writer.tag(1)?;
                    self.writer.count(items.len())?;
                    for item in items.iter() {
                        self.scalar(item)?;
                    }
                }
                source @ RetainedVectorSource::EvaluatorFileDepset(_) => {
                    self.writer.tag(2)?;
                    self.roots.file(self.writer, AuthoredFileDepset::Evaluator(source))?;
                }
                RetainedVectorSource::Depset(_) => self.refusal(Blocker::Depset),
                RetainedVectorSource::Mapped { .. } => unreachable!("mapped call above"),
            }
        }
        Ok(())
    }
}

fn admitted_sequence_member(value: &slug_build_api_v2::AnalysisValue) -> bool {
    use slug_build_api_v2::AnalysisValueKind::{Artifact, String, Tuple};
    value.original_origin().is_some() || match value.kind() {
        Artifact(_) | String(_) => true,
        Tuple([file, path]) => matches!(file.kind(), Artifact(_)) && matches!(path.kind(), String(_)),
        _ => false,
    }
}

fn platform_fact(writer: &mut WitnessWriter<'_>, fact: Option<&PlatformSemanticFact>) -> Result {
    writer.tag(u8::from(fact.is_some()))?;
    if let Some(fact) = fact {
        pairs(writer, fact.exec_properties.iter().map(|(key, value)| (key.as_str(), value.as_str())))?;
        optional_text(writer, fact.missing_toolchain_error.as_deref())?;
    }
    Ok(())
}

fn configured_key(writer: &mut WitnessWriter<'_>, key: &ConfiguredTargetKey) -> Result {
    let config = key.configuration().slug_configuration().ok_or(WitnessError::Unsupported)?;
    writer.label(key.label())?;
    // Native configuration already owns the exact canonical-byte digest.
    writer.count(config.canonical_bytes().len())?;
    writer.bytes(config.projection().as_bytes())?;
    writer.tag(u8::from(key.should_apply_rule_transition()))?;
    writer.tag(u8::from(key.toolchain_execution_platform().is_some()))?;
    if let Some(platform) = key.toolchain_execution_platform() {
        writer.label(platform)?;
    }
    Ok(())
}

fn optional_text(writer: &mut WitnessWriter<'_>, text: Option<&str>) -> Result {
    writer.tag(u8::from(text.is_some()))?;
    if let Some(text) = text {
        writer.text(text)?;
    }
    Ok(())
}

fn pairs<'a>(
    writer: &mut WitnessWriter<'_>,
    values: impl ExactSizeIterator<Item = (&'a str, &'a str)>,
) -> Result {
    writer.count(values.len())?;
    for (key, value) in values {
        writer.text(key)?;
        writer.text(value)?;
    }
    Ok(())
}
