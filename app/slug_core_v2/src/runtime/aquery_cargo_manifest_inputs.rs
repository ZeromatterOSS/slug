//! Bounded observational census for the pinned Cargo runfiles Args operand.

use std::fmt::Write as _;
use std::path::Path;

use slug_build_api_v2::ActionOutputKind;
use slug_build_api_v2::AnalysisArtifact;
use slug_build_api_v2::AnalysisDepset;
use slug_build_api_v2::AnalysisDepsetSuccessor;
use slug_build_api_v2::AnalysisValueType;
use slug_build_api_v2::ArtifactInputSource;
use slug_build_api_v2::RetainedArgCall;
use slug_build_api_v2::RetainedArgsInputs;
use slug_build_api_v2::RetainedCommandLineSegment;
use slug_build_api_v2::RetainedParamFileFormat;
use slug_build_api_v2::RetainedScalarValue;
use slug_build_api_v2::RetainedVectorOptions;
use slug_build_api_v2::RetainedVectorSource;
use slug_build_api_v2::SpawnSpec;
use slug_build_api_v2::published_value::FunctionOwnerDomain;
use slug_build_api_v2::published_value::PublishedNode;
use slug_build_api_v2::published_value::PublishedValueRef;

pub(super) const FAMILY: &str = "CargoBuildScriptRun";
const MAX_SLOTS: usize = 64;
const SOURCE_MEMBER: &str = "cargo/private/cargo_build_script.bzl";
// rules_rust 0.73.0, tracked archive member.
const SOURCE_SHA256: [u8; 32] = [
    0x61, 0x47, 0xdf, 0x93, 0x87, 0x23, 0xec, 0x58, 0xce, 0xf6, 0x46, 0x16, 0x98, 0x14, 0xc8, 0x5a,
    0x72, 0xfa, 0x0f, 0x74, 0x08, 0x04, 0x71, 0x75, 0x6e, 0x3c, 0x18, 0x91, 0xd0, 0x2f, 0x46, 0x30,
];

// Wire order for map_each_depset_only.cargo.dispositions.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
enum Disposition {
    RecipeShape,
    MapperShape,
    OperandShape,
    InputShape,
    SlotLimit,
    Missing,
    Ambiguous,
    RootNode,
    RootOccurrence,
    ChildNode,
    ChildOccurrence,
}

#[derive(Default)]
pub(super) struct Census {
    dispositions: [u32; Disposition::ChildOccurrence as usize + 1],
    native_only: u32,
}

impl Census {
    pub(super) fn observe(
        &mut self,
        spawn: &SpawnSpec,
        ordinal: u32,
        coordinate: &impl Fn(&AnalysisArtifact) -> Option<(u32, u32)>,
    ) {
        let disposition = self.classify(spawn, ordinal, coordinate);
        self.dispositions[disposition as usize] += 1;
    }

    pub(super) fn append(&self, output: &mut String) {
        if self.dispositions.iter().all(|&count| count == 0) {
            return;
        }
        output.push_str(r#","cargo":{"dispositions":["#);
        for (slot, count) in self.dispositions.iter().enumerate() {
            if slot != 0 {
                output.push(',');
            }
            write!(output, "{count}").unwrap();
        }
        write!(output, r#"],"native_only":{}}}"#, self.native_only).unwrap();
    }

    fn classify(
        &mut self,
        spawn: &SpawnSpec,
        ordinal: u32,
        coordinate: &impl Fn(&AnalysisArtifact) -> Option<(u32, u32)>,
    ) -> Disposition {
        let Some((inputs, mapper)) = manifest_call(spawn, ordinal, coordinate) else {
            return Disposition::RecipeShape;
        };
        if !pinned_mapper_header(mapper) {
            return Disposition::MapperShape;
        }
        let (mapped, native_only) = match inputs {
            RetainedArgsInputs::PublishedDepset(input) => (input.depset(), false),
            RetainedArgsInputs::Depset(input) => (input, true),
            RetainedArgsInputs::Sequence(_) => return Disposition::OperandShape,
        };
        // Canonically empty depsets cannot identify the authored occurrence.
        if mapped.element_type() != AnalysisValueType::Artifact {
            return Disposition::OperandShape;
        }
        self.native_only += u32::from(native_only);
        let [ArtifactInputSource::Depset(root)] = spawn.inputs().sources() else {
            return Disposition::InputShape;
        };
        input_binding(root.retained_depset(), mapped)
    }
}

fn manifest_call<'a>(
    spawn: &'a SpawnSpec,
    ordinal: u32,
    coordinate: &impl Fn(&AnalysisArtifact) -> Option<(u32, u32)>,
) -> Option<(&'a RetainedArgsInputs, &'a PublishedValueRef)> {
    let [
        RetainedCommandLineSegment::ArgsSnapshot(script),
        RetainedCommandLineSegment::ArgsSnapshot(manifest),
    ] = spawn.command_line().segments()
    else {
        return None;
    };
    let policy = manifest.param_file()?;
    if script.param_file().is_some()
        || !policy.use_always()
        || policy.flag_format() != "--cargo_manifest_args=@%s"
        || manifest.recipe().write_format() != RetainedParamFileFormat::Shell
    {
        return None;
    }
    let [
        RetainedArgCall::AddAll(directory),
        RetainedArgCall::Scalar(retain),
        RetainedArgCall::AddAll(mapped),
    ] = manifest.recipe().calls()
    else {
        return None;
    };
    let RetainedVectorSource::Sequence(values) = directory.source() else {
        return None;
    };
    let [RetainedScalarValue::Artifact(artifact @ AnalysisArtifact::Derived { output, .. })] =
        values.as_ref()
    else {
        return None;
    };
    // The published action declares the runfiles directory in output slot six.
    if output.kind() != ActionOutputKind::Directory
        || coordinate(artifact) != Some((ordinal, 6))
        || !default_vector(directory.options(), false)
        || !matches!(
            retain.authored_parts(),
            (None, RetainedScalarValue::String(_), None)
        )
        || !default_vector(mapped.options(), true)
    {
        return None;
    }
    let RetainedVectorSource::Mapped { inputs, mapper, .. } = mapped.source() else {
        return None;
    };
    Some((inputs, mapper.published_callable()))
}

fn default_vector(options: &RetainedVectorOptions, expand_directories: bool) -> bool {
    options.arg_name.is_none()
        && options.format_each.is_none()
        && options.before_each.is_none()
        && options.join_with.is_none()
        && options.format_joined.is_none()
        && options.terminate_with.is_none()
        && options.omit_if_empty
        && !options.uniquify
        && options.expand_directories == expand_directories
}

fn pinned_mapper_header(root: &PublishedValueRef) -> bool {
    let PublishedNode::Function(function) = root.node() else {
        return false;
    };
    let code = &function.code;
    let source = code.source.data();
    let label = &source.root.label;
    let repo = label.package().repo();
    root.original_slot().is_some()
        && function.symbol.owner().domain() == FunctionOwnerDomain::ConfiguredRule
        && code.name == "_runfiles_map"
        && (code.definition.start, code.definition.end) == (12_535, 12_553)
        && repo.as_str() == "rules_rust+"
        && label.package().package().as_str() == "cargo/private"
        && label.target().as_str() == "cargo_build_script.bzl"
        && source.root.source.archive_coordinate() == Some((repo, Path::new(SOURCE_MEMBER)))
        // The loader puts the defining module first in both its raw and
        // effective source tables. Match that exact row without scanning.
        && source.reachable.first().is_some_and(|row| {
            row.source_digest == SOURCE_SHA256 && row.identity == source.root
        })
}

fn input_binding(root: &AnalysisDepset, mapped: &AnalysisDepset) -> Disposition {
    input_binding_slot(root, mapped).0
}

fn input_binding_slot(
    root: &AnalysisDepset,
    mapped: &AnalysisDepset,
) -> (Disposition, Option<usize>) {
    let mapped_node = mapped.node_identity();
    let mut found = if root.shares_occurrence_with(mapped) {
        let binding = if root.node_identity() == mapped_node {
            Disposition::RootNode
        } else {
            Disposition::RootOccurrence
        };
        Some((binding, None))
    } else {
        None
    };
    if !root.has_implicit_direct_successors() {
        let children = root.successors();
        if children.len() > MAX_SLOTS {
            return (Disposition::SlotLimit, None);
        }
        for (index, slot) in children.enumerate() {
            let AnalysisDepsetSuccessor::Transitive(child) = slot else {
                continue;
            };
            if !child.shares_occurrence_with(mapped) {
                continue;
            }
            let disposition = if child.node_identity() == mapped_node {
                Disposition::ChildNode
            } else {
                Disposition::ChildOccurrence
            };
            if found.replace((disposition, Some(index))).is_some() {
                return (Disposition::Ambiguous, None);
            }
        }
    }
    found.unwrap_or((Disposition::Missing, None))
}

#[cfg(all(
    test,
    feature = "installed-cquery-diagnostic",
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
pub(super) mod installed {
    use super::*;

    pub(in crate::runtime) fn check_provider_file_join(
        action: &slug_analysis_v2::ConfiguredAction,
        ordinal: u32,
    ) -> Result<&'static str, &'static str> {
        use slug_analysis_v2::starlark_rule::configured_rule_default_runfiles_pair;
        use slug_build_api_v2::analysis_value::owner_witness::WitnessBudget;

        let spawn = action.spawn_spec().ok_or("cargo_spawn")?;
        let owner = action.context().owner();
        let artifact_owner = owner.artifact_owner();
        let coordinate = |artifact: &AnalysisArtifact| match artifact {
            AnalysisArtifact::Derived { owner, output }
                if owner == &artifact_owner && action.outputs().get(6) == Some(output) =>
            {
                Some((ordinal, 6))
            }
            _ => None,
        };
        let (inputs, mapper) =
            manifest_call(spawn, ordinal, &coordinate).ok_or("cargo_recipe_shape")?;
        if !pinned_mapper_header(mapper) {
            return Err("cargo_mapper_shape");
        }
        let PublishedNode::Function(function) = mapper.node() else {
            return Err("cargo_mapper_shape");
        };
        let [script, data] = configured_rule_default_runfiles_pair(
            function.symbol.owner(),
            owner,
            ["script", "data_runfiles"],
            &mut WitnessBudget::new(4096, 64 << 10),
        )
        .map_err(|_| "cargo_provider_authority")?;
        let RetainedArgsInputs::PublishedDepset(mapped) = inputs else {
            return Err("cargo_mapped_original");
        };
        let [ArtifactInputSource::Depset(declared)] = spawn.inputs().sources() else {
            return Err("cargo_action_input_shape");
        };
        let declared = declared.retained_depset();
        let route = match input_binding_slot(declared, mapped.depset()) {
            (Disposition::RootNode, None) => "root_node",
            (Disposition::ChildNode, Some(_)) => "child_node",
            (Disposition::RootOccurrence, None) => {
                validate_cargo_projection(mapped.original(), declared)?;
                "root_occurrence"
            }
            (Disposition::ChildOccurrence, Some(index)) => {
                let Some(AnalysisDepsetSuccessor::Transitive(child)) =
                    declared.successors().nth(index)
                else {
                    return Err("cargo_action_input_binding");
                };
                validate_cargo_projection(mapped.original(), &child)?;
                "child_occurrence"
            }
            _ => return Err("cargo_action_input_binding"),
        };
        join_provider_slots(mapped.original(), mapped.depset(), [script, data])?;
        if join_provider_slots(mapped.original(), mapped.depset(), [data, script])
            != Err("cargo_provider_slot")
        {
            return Err("cargo_swapped_providers_admitted");
        }
        Ok(route)
    }

    fn join_provider_slots(
        root: &PublishedValueRef,
        mapped: &AnalysisDepset,
        providers: [&AnalysisDepset; 2],
    ) -> Result<(), &'static str> {
        use slug_build_api_v2::DepsetOrder;

        let PublishedNode::Depset(row) = root.node() else {
            return Err("cargo_mapped_original");
        };
        if root.original_slot().is_none()
            || row.element_type != AnalysisValueType::Artifact
            || row.order != DepsetOrder::Default
            || providers[0].shares_occurrence_with(providers[1])
        {
            return Err("cargo_provider_shape");
        }
        let edges = root
            .arena()
            .depset_inputs(row)
            .map_err(|_| "cargo_mapped_edges")?;
        let mut children = mapped.successors();
        if edges.len() != 2 || children.len() != 2 {
            return Err("cargo_mapped_arity");
        }
        for (provider, edge) in providers.into_iter().zip(edges.iter()) {
            if !edge.is_transitive()
                || provider.element_type() != AnalysisValueType::Artifact
                || provider.order() != DepsetOrder::Default
                || provider.singleton_value().is_some()
            {
                return Err("cargo_provider_shape");
            }
            let Some(AnalysisDepsetSuccessor::Transitive(child)) = children.next() else {
                return Err("cargo_provider_shape");
            };
            if !child.shares_occurrence_with(provider) {
                return Err("cargo_provider_slot");
            }
            let original = root
                .arena()
                .resolve(edge.edge())
                .map_err(|_| "cargo_mapped_edges")?;
            // PublishedArgs authenticated the mapped native DAG against the sealed
            // original. A separately lowered native view needs that same check.
            if child.node_identity() != provider.node_identity() {
                validate_cargo_projection(&original, provider)?;
            }
        }
        Ok(())
    }

    fn validate_cargo_projection(
        original: &PublishedValueRef,
        native: &AnalysisDepset,
    ) -> Result<(), &'static str> {
        use slug_build_api_v2::published_value::PublishedValueError;

        original
            .validate_depset_projection(native, |bytes| {
                if bytes > 64 << 10 {
                    return Err(PublishedValueError::Limit("Cargo File join scratch"));
                }
                Ok(())
            })
            .map_err(|_| "cargo_file_projection")
    }
}

#[test]
fn cargo_input_binding_distinguishes_a_raw_occurrence_from_equal_contents_and_descendants() {
    use slug_build_api_v2::AnalysisValue;
    use slug_build_api_v2::DepsetOrder;
    use slug_identity_v2::CanonicalLabel;

    let leaf = |label| {
        AnalysisValue::artifact(AnalysisArtifact::Source(
            CanonicalLabel::parse(label).unwrap(),
        ))
    };
    let new =
        |direct, transitive| AnalysisDepset::new(DepsetOrder::Default, direct, transitive).unwrap();
    let values = vec![leaf("@@//:file"), leaf("@@//:other")];
    let mapped = new(values.clone(), vec![]);
    let counterfeit = new(values.clone(), vec![]);
    let projected = AnalysisDepset::new_with_occurrence(
        mapped.occurrence(),
        DepsetOrder::Default,
        values,
        vec![],
    )
    .unwrap();
    let wrap = |child| new(vec![leaf("@@//:extra")], vec![child]);
    assert_eq!(input_binding(&mapped, &mapped), Disposition::RootNode);
    assert_eq!(
        input_binding(&projected, &mapped),
        Disposition::RootOccurrence
    );
    assert_eq!(
        input_binding(&wrap(mapped.clone()), &mapped),
        Disposition::ChildNode
    );
    assert_eq!(
        input_binding(&wrap(projected), &mapped),
        Disposition::ChildOccurrence
    );
    assert_eq!(
        input_binding(&wrap(counterfeit), &mapped),
        Disposition::Missing
    );
    assert_eq!(
        input_binding(&wrap(wrap(mapped.clone())), &mapped),
        Disposition::Missing
    );
}
