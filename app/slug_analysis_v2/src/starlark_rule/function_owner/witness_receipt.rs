//! Exact, bounded witness for admitted configured callable inputs.
use std::any::TypeId;

use slug_build_api_v2::ActionOutputKind;
use slug_build_api_v2::AnalysisArtifact;
use slug_build_api_v2::AnalysisDepset;
use slug_build_api_v2::AnalysisTargetReprKind;
use slug_build_api_v2::DepsetSuccessor;
use slug_build_api_v2::WorkspaceStatusArtifactKind;
use slug_build_api_v2::analysis_value::owner_witness::OriginalChargeRefusal;
use slug_build_api_v2::analysis_value::owner_witness::WitnessBudget;
use slug_build_api_v2::analysis_value::owner_witness::WitnessError;
use slug_build_api_v2::analysis_value::owner_witness::WitnessObservation;
use slug_build_api_v2::analysis_value::owner_witness::WitnessWriter;
use slug_build_api_v2::analysis_value::owner_witness::write_mixed_source_dependency_values_at;
use slug_build_api_v2::analysis_value::owner_witness::write_source_dependency_values;
use slug_build_api_v2::published_value::FunctionSymbolName;
use slug_build_api_v2::published_value::PublishedNode;
use slug_build_api_v2::published_value::PublishedValueRef;
use slug_build_api_v2::published_value::observe_closed_original_graph_witness;
use slug_build_api_v2::published_value::observe_compact_sealed_file_graph_with_configured_callables;
#[cfg(feature = "native-probe-observer")]
use slug_build_api_v2::published_value::OriginalLocator;
use slug_configuration_v2::SlugConfiguration;
use slug_loading_v2::attrs::AttributeKind;
use slug_loading_v2::attrs::write_attribute_kind;
use slug_loading_v2::attrs::write_coerced_attribute;
use slug_loading_v2::function_owner::configured_callable_source_witness;
#[cfg(feature = "native-probe-observer")]
use slug_loading_v2::function_owner::BzlOwnerBudgetRefusal;
#[cfg(feature = "native-probe-observer")]
use slug_loading_v2::function_owner::observe_canonical_configured_bzl_owner;
#[cfg(feature = "native-probe-observer")]
use slug_loading_v2::function_owner::observe_compact_configured_bzl_owner;
use slug_loading_v2::function_owner::write_compact_configured_bzl_owner;
use slug_loading_v2::function_owner::write_configured_bzl_owner;
use slug_loading_v2::package::write_configured_rule_implementation;

use super::*;
use crate::result::ConfiguredActionAspectProvenance;
use crate::result::ConfiguredActionToolchainContext;
use crate::result::PlatformSemanticFact;

type Written = Result<(), WitnessError>;

#[derive(Clone, Copy)]
enum ConfigurationFrame {
    CanonicalBytes,
    Projection,
}

impl ConfigurationFrame {
    fn write(self, writer: &mut WitnessWriter<'_>, value: &SlugConfiguration) -> Written {
        match self {
            Self::CanonicalBytes => writer.bytes(value.canonical_bytes()),
            Self::Projection => {
                // Construction commits these exact canonical bytes, including
                // configuration kind, native/target options and retained host
                // facts. A single frame charges one visit in either encoding.
                let length = u64::try_from(value.canonical_bytes().len())
                    .map_err(|_| WitnessError::Limit)?;
                let mut commitment = [0; 40];
                commitment[..8].copy_from_slice(&length.to_be_bytes());
                commitment[8..].copy_from_slice(value.projection().as_bytes());
                writer.bytes(&commitment)
            }
        }
    }

    fn write_callable_owner(self, writer: &mut WitnessWriter<'_>, owner: &FunctionEvaluationOwner) -> Written {
        match self {
            Self::CanonicalBytes => write_configured_bzl_owner(writer, owner),
            Self::Projection => write_compact_configured_bzl_owner(writer, owner),
        }
    }
}

// Match the bounded C++ receipt scale. This is prepaid from the optional
// witness budget and applies only when a producer has original provider rows.
const MIXED_DESCRIPTOR_LIMIT: usize = 4096;
const MIXED_SCRATCH_BYTES: usize = 1 << 20;

#[doc(hidden)]
pub fn configured_rule_owner_witness(
    owner: &FunctionEvaluationOwner,
    budget: &mut WitnessBudget,
) -> Result<[u8; 32], WitnessError> {
    configured_rule_owner_witness_at(
        owner,
        budget,
        ConfigurationFrame::CanonicalBytes,
        |_, _| {},
        &mut |_| {},
        false,
        #[cfg(feature = "native-probe-observer")]
        None,
    )
}

/// Commit a configured callback's exact owner using the caller's free scratch.
#[doc(hidden)]
pub fn compact_configured_rule_owner_witness(
    owner: &FunctionEvaluationOwner,
    budget: &mut WitnessBudget,
    scratch: usize,
) -> Result<[u8; 32], WitnessError> {
    budget.limit_scratch(scratch);
    configured_rule_owner_witness_at(
        owner, budget, ConfigurationFrame::Projection, |_, _| {}, &mut |_| {}, false,
        #[cfg(feature = "native-probe-observer")]
        None,
    )
}

/// Last stage observed on the same compact encoder and scratch allowance.
#[cfg(feature = "native-probe-observer")]
#[doc(hidden)]
#[derive(Clone, Copy)]
pub struct CompactConfiguredOwnerStop {
    pub phase: &'static str,
    pub entry: (usize, usize),
    pub left: (usize, usize),
    pub refused: Option<(&'static str, [usize; 2], [usize; 2])>,
}

#[cfg(feature = "native-probe-observer")]
#[doc(hidden)]
pub fn observe_compact_configured_rule_owner_attempt(
    owner: &FunctionEvaluationOwner,
    budget: &mut WitnessBudget,
    scratch: usize,
    stop: &mut Option<CompactConfiguredOwnerStop>,
) -> Result<[u8; 32], WitnessError> {
    let last = std::cell::Cell::new(("owner", budget.remaining()));
    budget.limit_scratch(scratch);
    let mut original = None;
    let mut callable = None;
    let result = configured_rule_owner_witness_at(
        owner, budget, ConfigurationFrame::Projection,
        |phase, balance| last.set((phase, balance)),
        &mut |event| match event {
            WitnessObservation::Phase(phase, balance) => last.set((phase, balance)),
            WitnessObservation::OriginalRefusal(refusal) => original = Some(refusal),
            WitnessObservation::OriginalBodyRefusal { .. } => {}
            WitnessObservation::OriginalLocator(_) => unreachable!("locator disabled"),
        },
        false,
        Some(&mut callable),
    );
    *stop = result.is_err().then(|| {
        let (phase, entry) = last.get();
        let refused = if let Some((_, debit)) = callable {
            Some((debit.component, debit.available, debit.requested))
        } else {
            original.map(|debit| {
                let site = debit.prefix_progress.and_then(|progress| progress.codec)
                    .unwrap_or(debit.site);
                (site, debit.available, debit.requested)
            })
        };
        CompactConfiguredOwnerStop { phase, entry, left: budget.remaining(), refused }
    });
    result
}

/// Locate a refusal using the ordinary configured-owner encoding.
#[cfg(feature = "native-probe-observer")]
#[doc(hidden)]
pub fn observe_canonical_configured_rule_owner_witness(
    owner: &FunctionEvaluationOwner,
    budget: &mut WitnessBudget,
    action: &std::sync::Arc<ConfiguredActionOwnerContext>,
) -> (
    &'static str,
    Result<(), WitnessError>,
    Option<(usize, BzlOwnerBudgetRefusal)>,
    Option<TopologyToolchainProbe>,
) {
    let mut phase = "owner";
    let mut callable = None;
    let result = configured_rule_owner_witness_at(
        owner,
        budget,
        ConfigurationFrame::CanonicalBytes,
        |site, _| phase = site,
        &mut |_| {},
        false,
        Some(&mut callable),
    );
    let topology = if phase == "topology_toolchain"
        && matches!(&result, Err(WitnessError::Unsupported))
    {
        topology_toolchain_probe(owner, action)
    } else {
        None
    };
    (phase, result.map(|_| ()), callable, topology)
}

#[cfg(feature = "native-probe-observer")]
#[doc(hidden)]
pub struct TopologyToolchainProbe {
    pub topology: [usize; 3],
    pub default: Option<[usize; 2]>,
    pub rows: [Option<[u8; 7]>; 4],
    pub body: Option<ToolchainBodyProbe>,
    pub work: usize,
}

#[cfg(feature = "native-probe-observer")]
#[doc(hidden)]
pub struct ToolchainBodyProbe {
    pub members: [usize; 3],
    pub first_unsupported: Option<[usize; 2]>,
    pub template_alias: Option<[usize; 2]>,
}

#[cfg(feature = "native-probe-observer")]
fn topology_toolchain_probe(
    owner: &FunctionEvaluationOwner,
    action: &std::sync::Arc<ConfiguredActionOwnerContext>,
) -> Option<TopologyToolchainProbe> {
    use std::sync::Arc;

    use crate::key::ConfigurationKind;
    use crate::result::ConfiguredToolchainSelection;

    const WORK: usize = 256;
    let mut budget = WitnessBudget::new(WORK, 0);
    budget.charge(1, 0).ok()?;
    let (_, inputs) = configured_rule_parts(owner).ok()?;
    let groups = &inputs.exec_groups;
    let topology = groups.toolchain_topology().toolchain()?;
    let config = |key: &ConfiguredTargetKey| match key.configuration().kind() {
        ConfigurationKind::Target => 1,
        ConfigurationKind::Exec => 2,
        ConfigurationKind::HostLike => 3,
        ConfigurationKind::NoConfig => 4,
    };
    let role = |key: &ConfiguredTargetKey| {
        let label = key.label();
        let package = label.package();
        match (package.repo().as_str(), package.package().as_str(), label.target().as_str()) {
            ("rules_rust+", "rust", "toolchain_type") => 1,
            ("bazel_tools", "tools/cpp", "toolchain_type") => 2,
            ("rules_cc+", "cc", "toolchain_type") => 3,
            _ => 0,
        }
    };
    let mut probe = TopologyToolchainProbe {
        topology: [
            groups.rows().len(),
            topology.rows().len(),
            usize::from(config(topology.execution_platform())),
        ],
        default: None,
        rows: [None; 4],
        body: None,
        work: 0,
    };
    for (index, group) in groups.rows().iter().take(8).enumerate() {
        budget.charge(1, 0).ok()?;
        if group.identity() == &ConfiguredExecGroup::Default {
            let default = group.action_context();
            let same = |context: &ConfiguredActionOwnerContext| {
                context.toolchain().is_some_and(|value| Arc::ptr_eq(value, topology))
            };
            let aliases = usize::from(same(default))
                | (usize::from(Arc::ptr_eq(default, inputs.cc_context.owner_default_execution())) << 1)
                | (usize::from(Arc::ptr_eq(default, action)) << 2)
                | (usize::from(same(action)) << 3);
            probe.default = Some([index, aliases]);
            break;
        }
    }
    let mut body: Option<(usize, &ConfiguredToolchainSelection, bool)> = None;
    for (index, (row, out)) in topology.rows().iter().zip(&mut probe.rows).enumerate() {
        budget.charge(8, 0).ok()?;
        let requested = role(row.requested());
        let actual = role(row.actual());
        let mut flags = u8::from(row.mandatory());
        let [implementation, actual_implementation] = row.selected().map_or([0; 2], |selected| {
            flags |= 2;
            flags |= u8::from(selected.info().original_origin().is_some()) << 2;
            flags |= u8::from(selected.template_variable_info().is_some()) << 3;
            let rust = requested == 1 || actual == 1;
            if body.is_none_or(|(_, _, prior_rust)| rust && !prior_rust) {
                body = Some((index, selected, rust));
            }
            [config(selected.implementation()), config(selected.actual_implementation())]
        });
        *out = Some([
            requested,
            actual,
            config(row.requested()),
            config(row.actual()),
            flags,
            implementation,
            actual_implementation,
        ]);
    }
    probe.body = body.and_then(|(index, selected, _)| {
        toolchain_body_probe(index, selected, &mut budget)
    });
    probe.work = WORK - budget.remaining().0;
    Some(probe)
}

#[cfg(feature = "native-probe-observer")]
fn toolchain_body_probe(
    row: usize,
    selected: &crate::result::ConfiguredToolchainSelection,
    budget: &mut WitnessBudget,
) -> Option<ToolchainBodyProbe> {
    use slug_build_api_v2::AnalysisValueKind;
    use slug_build_api_v2::AnalysisValueType;
    use slug_build_api_v2::published_value::PublishedNode;

    budget.charge(2, 0).ok()?;
    let original = selected.info().original_origin()?;
    let PublishedNode::Provider(provider) = original.node() else {
        return None;
    };
    if provider.identity.as_ref() != selected.info().identity() {
        return None;
    }
    let edges = original.arena().edges(provider.values).ok()?;
    if edges.len() != provider.names.len() {
        return None;
    }
    let mut probe = ToolchainBodyProbe {
        members: [row, edges.len(), 0],
        first_unsupported: None,
        template_alias: None,
    };
    for (index, edge) in edges.iter().take(96).enumerate() {
        if budget.charge(2, 0).is_err() {
            break;
        }
        let child = original.arena().resolve(edge).ok()?;
        probe.members[2] += 1;
        let category = match child.node() {
            PublishedNode::Leaf(leaf) if leaf.scalar().is_some() => 0,
            PublishedNode::List(_) => 0,
            PublishedNode::Provider(row) if row.files_to_run.is_none() => 0,
            PublishedNode::Depset(set) if set.element_type == AnalysisValueType::Artifact => 1,
            PublishedNode::Depset(_) => 2,
            PublishedNode::SourceArtifact(_) => 3,
            PublishedNode::Function(_) => 4,
            PublishedNode::Intrinsic(_) => 5,
            PublishedNode::Native(atom) => match atom.value().kind() {
                AnalysisValueKind::TemplateVariableInfo(value) => {
                    let alias = selected.template_variable_info().map_or(0, |separate| {
                        if value == separate { 1 } else { 2 }
                    });
                    probe.template_alias.get_or_insert([index, alias]);
                    6
                }
                AnalysisValueKind::Artifact(_) => 3,
                AnalysisValueKind::Provider(info) if info.identity().is_builtin("CcInfo") => 7,
                _ => 9,
            },
            PublishedNode::Dictionary(_) | PublishedNode::Struct { .. } => 8,
            _ => 10,
        };
        if category != 0 {
            probe.first_unsupported.get_or_insert([index, category]);
        }
        if probe.first_unsupported.is_some() && probe.template_alias.is_some() {
            break;
        }
    }
    Some(probe)
}

#[cfg(feature = "native-probe-observer")]
type LocatedOriginal = (usize, [u8; 32], [u8; 32], OriginalLocator);

#[cfg(feature = "native-probe-observer")]
fn locate_configured_original(
    owner: &FunctionEvaluationOwner,
    path: &OriginalLocator,
    provider: &slug_build_api_v2::ProviderIdentity,
) -> Option<LocatedOriginal> {
    let (_, inputs) = configured_rule_parts(owner).ok()?;
    let (order, dependency) = inputs
        .dependencies
        .iter()
        .take(MIXED_DESCRIPTOR_LIMIT)
        .enumerate()
        .filter(|(_, dependency)| dependency.providers.requires_original_witness())
        .nth(usize::from(path.mixed_root))?;
    let slug_build_api_v2::ProviderIdentity::User(provider) = provider else {
        return None;
    };

    // These selection commitments have their own fixed diagnostic allowance.
    let mut budget = WitnessBudget::new(64, 128 << 10);
    let mut writer = WitnessWriter::new(&mut budget, b"slug-cpp-original-locator-owner-v1").ok()?;
    write_node_key(&mut writer, &dependency.key, ConfigurationFrame::CanonicalBytes).ok()?;
    let key = writer.finish();
    let mut writer = WitnessWriter::new(&mut budget, b"slug-cpp-original-locator-provider-v1").ok()?;
    writer.text(provider.source_label()).ok()?;
    writer.text(provider.exported_name()).ok()?;
    Some((order, key, writer.finish(), *path))
}

/// Sample the compact callable source frames on the exact configured owner.
#[cfg(feature = "native-probe-observer")]
#[doc(hidden)]
pub fn observe_configured_rule_owner_witness(
    owner: &FunctionEvaluationOwner,
    selected: Option<&ConfiguredTargetKey>,
    budget: &mut WitnessBudget,
) -> (
    Option<bool>,
    &'static str,
    Option<WitnessError>,
    Option<(usize, BzlOwnerBudgetRefusal)>,
    Option<(&'static str, [usize; 4], Option<OriginalChargeRefusal>)>,
    Option<Option<LocatedOriginal>>,
) {
    let bounded_label = |label: &slug_identity_v2::CanonicalLabel| {
        let package = label.package();
        [package.repo().as_str(), package.package().as_str(), label.target().as_str()]
            .into_iter().all(|part| part.len() <= 1 << 12)
    };
    let bounded_key = |key: &ConfiguredTargetKey| {
        bounded_label(key.label())
            && key.toolchain_execution_platform().is_none_or(|label| bounded_label(label))
            && key.configuration().slug_configuration().is_some_and(|config| {
                config.canonical_bytes().len() <= 64 << 10
            })
    };
    let matched = selected.and_then(|selected| {
        let (part, _) = configured_rule_parts(owner).ok()?;
        (bounded_key(selected) && bounded_key(&part.key)).then(|| &part.key == selected)
    });
    let mut phase = "owner";
    let mut callable_refusal = None;
    let mut mixed_entry = None;
    let mut original_refusal = None;
    let mut locator = None;
    let result = configured_rule_owner_witness_at(
        owner,
        budget,
        ConfigurationFrame::Projection,
        |site, _| phase = site,
        &mut |event| match event {
            WitnessObservation::Phase(site, remaining) => mixed_entry = Some((site, remaining)),
            WitnessObservation::OriginalRefusal(refusal) => {
                // Preserve the existing mixed-body diagnostic protocol. The
                // compact attempt observer above also reports registry gates.
                if matches!(mixed_entry, Some(("original_body", _))) {
                    original_refusal = Some(refusal);
                }
            }
            WitnessObservation::OriginalBodyRefusal { .. } => {}
            WitnessObservation::OriginalLocator(path) => {
                locator = Some(path.and_then(|(path, provider)| {
                    locate_configured_original(owner, path, provider)
                }));
            }
        },
        matched == Some(true),
        Some(&mut callable_refusal),
    );
    let mixed_usage = mixed_entry.map(|(site, (entry_work, entry_bytes))| {
        let (work, bytes) = budget.remaining();
        (
            site,
            [entry_work, entry_bytes, work, bytes],
            original_refusal,
        )
    });
    (matched, phase, result.err(), callable_refusal, mixed_usage, locator)
}

fn configured_rule_owner_witness_at(
    owner: &FunctionEvaluationOwner,
    budget: &mut WitnessBudget,
    configuration: ConfigurationFrame,
    mut phase: impl FnMut(&'static str, (usize, usize)),
    mixed_phase: &mut impl FnMut(WitnessObservation<'_>),
    locate_refusal: bool,
    #[cfg(feature = "native-probe-observer")] callable_refusal: Option<
        &mut Option<(usize, BzlOwnerBudgetRefusal)>,
    >,
) -> Result<[u8; 32], WitnessError> {
    phase("owner", budget.remaining());
    budget.charge(1, 0)?;
    let (key, inputs) = configured_rule_parts(owner)?;
    let late_bound = inputs
        .implementation
        .late_bound_rule_attributes()
        .next()
        .is_some();
    let has_subrule = inputs.implementation.attached_subrule_count() != 0;
    let domain: &[u8] = match (late_bound, has_subrule) {
        (false, false) => b"slug-configured-rule-owner-v1",
        (true, false) => b"slug-configured-rule-owner-late-bound-v1",
        (false, true) => b"slug-configured-rule-owner-direct-subrule-v1",
        (true, true) => b"slug-configured-rule-owner-direct-subrule-late-bound-v1",
    };
    phase("key", budget.remaining());
    let mut writer = match configuration {
        ConfigurationFrame::CanonicalBytes => WitnessWriter::new(budget, domain)?,
        ConfigurationFrame::Projection => {
            let mut writer = WitnessWriter::new_with_native_configuration_commitments(
                budget,
                b"slug-configured-rule-owner-compact-source-config-v4",
            )?;
            writer.bytes(domain)?;
            writer
        }
    };
    write_key(&mut writer, &key.key, configuration)?;
    write_inputs(
        &mut writer,
        inputs,
        configuration,
        &mut phase,
        mixed_phase,
        locate_refusal,
        #[cfg(feature = "native-probe-observer")]
        callable_refusal,
    )?;
    Ok(writer.finish())
}

#[derive(Clone, Copy)]
pub struct ConfiguredRunfilesDependency<'a> {
    target: &'a ConfiguredTargetKey,
    files: &'a AnalysisDepset,
    dependency: &'a DependencyValidity,
    implementation: &'a StarlarkRuleImplementation,
}

impl<'a> ConfiguredRunfilesDependency<'a> {
    pub fn target(self) -> &'a ConfiguredTargetKey {
        self.target
    }

    pub fn files(self) -> &'a AnalysisDepset {
        self.files
    }

    /// Authenticate the exact artifact exposed by ctx.executable for this
    /// already selected dependency. This does not inspect its producer.
    pub fn executable_for(
        self,
        attribute: &str,
        budget: &mut WitnessBudget,
    ) -> Result<&'a AnalysisArtifact, WitnessError> {
        budget.charge(1, self.dependency.attribute.len())?;
        if self.dependency.attribute != attribute {
            return Err(WitnessError::Unsupported);
        }
        let mut selected = false;
        for schema in self.implementation.schema() {
            budget.charge(1, schema.declaration_name().len())?;
            if schema.declaration_name() == attribute {
                if selected || schema.kind() != AttributeKind::Label || !schema.executable() {
                    return Err(WitnessError::Unsupported);
                }
                selected = true;
            }
        }
        if !selected {
            return Err(WitnessError::Unsupported);
        }
        let executable = self.dependency.executable.as_ref()
            .and_then(|provider| provider.executable())
            .ok_or(WitnessError::Unsupported)?;
        let AnalysisArtifact::Derived { owner, output } = executable else {
            return Err(WitnessError::Unsupported);
        };
        budget.charge(1, owner.configuration().len())?;
        if output.kind() != ActionOutputKind::File || owner != &self.target.artifact_owner() {
            return Err(WitnessError::Unsupported);
        }
        Ok(executable)
    }
}

/// Borrow two ordered DefaultInfo.default_runfiles.files roots and their exact
/// configured dependency keys from the providers supplied to the evaluator.
#[doc(hidden)]
pub fn configured_rule_default_runfiles_pair<'a>(
    owner: &'a FunctionEvaluationOwner,
    expected_owner: &ConfiguredTargetKey,
    attributes: [&str; 2],
    budget: &mut WitnessBudget,
) -> Result<[ConfiguredRunfilesDependency<'a>; 2], WitnessError> {
    budget.charge(1, 0)?;
    let (key, inputs) = configured_rule_parts(owner)?;
    if &key.key != expected_owner || attributes[0] == attributes[1] {
        return Err(WitnessError::Unsupported);
    }
    let mut selected = [None; 2];
    for dependency in &inputs.dependencies {
        budget.charge(1, dependency.attribute.len())?;
        let Some(slot) = attributes
            .iter()
            .position(|name| *name == dependency.attribute.as_str())
        else {
            continue;
        };
        if dependency.filtered
            || dependency.repr_kind != AnalysisTargetReprKind::Rule
            || dependency.alias.is_some()
        {
            return Err(WitnessError::Unsupported);
        }
        let target = dependency.key.configured_target().ok_or(WitnessError::Unsupported)?;
        let files = dependency
            .providers
            .default_runfiles_files_for_witness()
            .ok_or(WitnessError::Unsupported)?;
        let admitted = ConfiguredRunfilesDependency {
            target,
            files,
            dependency,
            implementation: &inputs.implementation,
        };
        if selected[slot].replace(admitted).is_some() {
            return Err(WitnessError::Unsupported);
        }
    }
    let [Some(first), Some(second)] = selected else {
        return Err(WitnessError::Unsupported);
    };
    Ok([first, second])
}

fn configured_rule_parts(
    owner: &FunctionEvaluationOwner,
) -> Result<(&StableKey, &InputValidity), WitnessError> {
    if owner.domain() != FunctionOwnerDomain::ConfiguredRule {
        return Err(WitnessError::Unsupported);
    }
    let key = owner.stable_key();
    let inputs = owner.input_validity();
    // as_any is implemented by the part. Authenticate the actual dynamic type
    // before borrowing private fields through it.
    if Any::type_id(key) != TypeId::of::<StableKey>()
        || Any::type_id(inputs) != TypeId::of::<InputValidity>()
    {
        return Err(WitnessError::Invalid);
    }
    let key = key
        .as_any()
        .downcast_ref::<StableKey>()
        .ok_or(WitnessError::Invalid)?;
    let inputs = inputs
        .as_any()
        .downcast_ref::<InputValidity>()
        .ok_or(WitnessError::Invalid)?;
    Ok((key, inputs))
}

fn optional<T>(
    writer: &mut WitnessWriter<'_>,
    value: Option<T>,
    write: impl FnOnce(&mut WitnessWriter<'_>, T) -> Written,
) -> Written {
    writer.tag(u8::from(value.is_some()))?;
    if let Some(value) = value {
        write(writer, value)?;
    }
    Ok(())
}

fn write_key(
    writer: &mut WitnessWriter<'_>,
    key: &ConfiguredTargetKey,
    configuration: ConfigurationFrame,
) -> Written {
    writer.label(key.label())?;
    let config = key
        .configuration()
        .slug_configuration()
        .ok_or(WitnessError::Unsupported)?;
    configuration.write(writer, config)?;
    writer.tag(u8::from(key.should_apply_rule_transition()))?;
    optional(
        writer,
        key.toolchain_execution_platform(),
        |writer, label| writer.label(label),
    )
}

#[derive(Clone, Copy)]
enum ToolchainMetadata {
    Unfinished,
    MissingPayloadRoot([u8; 32]),
    BoundPayloadRoots([u8; 32]),
}

// The caller prepays the bounded roster of witnesses before entering each proof.
const _: () = {
    assert!(std::mem::size_of::<ToolchainMetadata>() == std::mem::size_of::<Option<[u8; 32]>>());
    assert!(std::mem::align_of::<ToolchainMetadata>() == std::mem::align_of::<Option<[u8; 32]>>());
};

/// The metadata is complete independently of whether every selected body closes.
#[doc(hidden)]
pub struct ActionToolchainWitness {
    pub rows: usize,
    pub visited_selected: usize,
    metadata: ToolchainMetadata,
    pub payload_phase: &'static str,
    pub payload_entry: Option<(usize, usize)>,
    pub original_refusal: Option<OriginalChargeRefusal>,
    pub first_unproved: Option<(&'static str, usize, &'static str)>,
    pub payload: Result<[u8; 32], WitnessError>,
}

impl ActionToolchainWitness {
    pub fn metadata(&self) -> Option<[u8; 32]> {
        match self.metadata {
            ToolchainMetadata::Unfinished => None,
            ToolchainMetadata::MissingPayloadRoot(digest)
            | ToolchainMetadata::BoundPayloadRoots(digest) => Some(digest),
        }
    }

    pub fn payload_roots_bound(&self) -> bool {
        matches!(self.metadata, ToolchainMetadata::BoundPayloadRoots(_))
    }
}

/// Each action owns an independent ordered provider publication comparison.
/// Standalone TemplateVariableInfo compares by ordered strings in this scope.
#[doc(hidden)]
pub fn observe_action_toolchain_context(
    context: &ConfiguredActionToolchainContext,
    budget: &mut WitnessBudget,
) -> ActionToolchainWitness {
    observe_action_toolchain_at(context, budget, Some(0), None).0
}

/// Prove an action's selected toolchain payload using a scoped File authority.
#[doc(hidden)]
pub fn observe_action_toolchain_context_with_files(
    context: &ConfiguredActionToolchainContext,
    budget: &mut WitnessBudget,
    mut verify_file: impl FnMut(&AnalysisArtifact, &mut WitnessBudget) -> Written,
) -> ActionToolchainWitness {
    observe_action_toolchain_at(context, budget, Some(0), Some(&mut verify_file)).0
}

/// Two already-bound actions may transfer unused work between their proof
/// windows only when they borrow the same immutable context. The payload
/// keeps the first action's byte and scratch limits.
#[doc(hidden)]
pub fn observe_shared_action_toolchain_contexts(
    contexts: [&Arc<ConfiguredActionToolchainContext>; 2],
    offered: (usize, usize),
    parent: &mut WitnessBudget,
) -> Result<Option<[(ActionToolchainWitness, [usize; 2]); 2]>, WitnessError> {
    observe_shared_action_toolchain_contexts_at(contexts, offered, parent, None, false)
}

/// Apply one borrowed File authority to the shared, authenticated payload body.
#[doc(hidden)]
pub fn observe_shared_action_toolchain_contexts_with_files(
    contexts: [&Arc<ConfiguredActionToolchainContext>; 2],
    offered: (usize, usize),
    parent: &mut WitnessBudget,
    mut verify_file: impl FnMut(&AnalysisArtifact, &mut WitnessBudget) -> Written,
) -> Result<Option<[(ActionToolchainWitness, [usize; 2]); 2]>, WitnessError> {
    observe_shared_action_toolchain_contexts_at(contexts, offered, parent, Some(&mut verify_file), false)
}

/// Explicit enclosing-owner work grant for an already-bound shared context.
/// Both metadata windows and the first payload's byte/scratch limits remain
/// unchanged. Only the unused enclosing work is additionally available to the
/// single payload proof, after both exact original-root bindings succeed.
#[doc(hidden)]
pub fn observe_shared_action_toolchain_contexts_with_parent_work_and_files(
    contexts: [&Arc<ConfiguredActionToolchainContext>; 2],
    offered: (usize, usize),
    parent: &mut WitnessBudget,
    mut verify_file: impl FnMut(&AnalysisArtifact, &mut WitnessBudget) -> Written,
) -> Result<Option<[(ActionToolchainWitness, [usize; 2]); 2]>, WitnessError> {
    observe_shared_action_toolchain_contexts_at(contexts, offered, parent, Some(&mut verify_file), true)
}

type ToolchainFileAuthority<'a> = dyn FnMut(&AnalysisArtifact, &mut WitnessBudget) -> Written + 'a;

fn observe_shared_action_toolchain_contexts_at(
    contexts: [&Arc<ConfiguredActionToolchainContext>; 2],
    offered: (usize, usize),
    parent: &mut WitnessBudget,
    verify_file: Option<&mut ToolchainFileAuthority<'_>>,
    lend_parent_work: bool,
) -> Result<Option<[(ActionToolchainWitness, [usize; 2]); 2]>, WitnessError> {
    let [first, second] = contexts;
    if !Arc::ptr_eq(first, second) {
        return Ok(None);
    }
    let (work, bytes) = parent.remaining();
    if offered.0 > work / 2 || offered.1 > bytes / 2 {
        return Ok(None);
    }

    let mut second_budget = WitnessBudget::new(offered.0, offered.1);
    let (mut second, _) = observe_action_toolchain_at(second, &mut second_budget, None, None);
    let (second_work, second_bytes) = second_budget.remaining();
    let second_ready = second.payload_roots_bound();
    // `offered.0 <= work / 2` above makes subtraction and addition exact.
    // Second metadata work and the first window remain singly owned; only
    // their actual unused balance plus the enclosing residual can be loaned.
    // The first payload enters its pooled proof only after its own roots bind.
    let loan = if second_ready {
        let enclosing = if lend_parent_work { work - 2 * offered.0 } else { 0 };
        second_work + enclosing
    } else {
        0
    };

    let mut first_budget = WitnessBudget::new(offered.0, offered.1);
    let (first, loan_spent) = observe_action_toolchain_at(first, &mut first_budget, Some(loan), verify_file);
    let (first_work, first_bytes) = first_budget.remaining();
    let first_spent = [offered.0 - first_work + loan_spent, offered.1 - first_bytes];
    let second_spent = [offered.0 - second_work, offered.1 - second_bytes];
    parent.charge(
        first_spent[0] + second_spent[0],
        first_spent[1] + second_spent[1],
    )?;

    if second_ready && let Ok(digest) = first.payload {
        second.payload = Ok(digest);
        second.payload_phase = "shared_complete";
    }
    Ok(Some([(first, first_spent), (second, second_spent)]))
}

fn observe_action_toolchain_at(
    context: &ConfiguredActionToolchainContext,
    budget: &mut WitnessBudget,
    payload_work_loan: Option<usize>,
    mut verify_file: Option<&mut ToolchainFileAuthority<'_>>,
) -> (ActionToolchainWitness, usize) {
    const MAX_ROWS: usize = 16;
    const DESCRIPTORS: usize = 512;
    const SCRATCH: usize = 256 << 10;
    let rows = context.rows().len();
    let mut selected = 0;
    let mut metadata = ToolchainMetadata::Unfinished;
    let mut first_unproved = None;
    let mut payload_phase = "selection";
    let mut payload_entry = None;
    let mut original_refusal = None;
    let mut loan_spent = 0;
    let payload = (|| {
        if rows > MAX_ROWS {
            return Err(WitnessError::Limit);
        }
        let root_bytes = std::mem::size_of::<Vec<&PublishedValueRef>>()
            + rows * std::mem::size_of::<&PublishedValueRef>();
        budget.charge(1, root_bytes)?;
        let mut roots = Vec::new();
        roots.try_reserve_exact(rows).map_err(|_| WitnessError::Limit)?;
        if roots.capacity() != rows {
            return Err(WitnessError::Limit);
        }

        let encoding = ConfigurationFrame::Projection;
        let mut writer = WitnessWriter::new(budget, b"slug-action-toolchain-metadata-v1")?;
        write_key(&mut writer, context.execution_platform(), encoding)?;
        writer.count(rows)?;
        for (index, row) in context.rows().iter().enumerate() {
            write_key(&mut writer, row.requested(), encoding)?;
            write_key(&mut writer, row.actual(), encoding)?;
            writer.tag(u8::from(row.mandatory()))?;
            optional(&mut writer, row.selected(), |writer, value| {
                selected += 1;
                writer.label(value.declaration())?;
                write_key(writer, value.implementation(), encoding)?;
                write_key(writer, value.actual_implementation(), encoding)?;
                optional(writer, value.template_variable_info(), |writer, info| {
                    writer.count(info.variables().len())?;
                    for (name, text) in info.variables().iter() {
                        writer.text(name)?;
                        writer.text(text)?;
                    }
                    Ok(())
                })?;
                let info = value.info();
                match info.original_origin() {
                    Some(root) if info.identity().is_builtin("ToolchainInfo")
                        && root.original_slot().is_some()
                        && matches!(root.node(), PublishedNode::Provider(body)
                            if body.identity.as_ref() == info.identity()) =>
                    {
                        roots.push(root);
                    }
                    _ => {
                        first_unproved.get_or_insert(("selection", index, "provider_origin"));
                    }
                }
                Ok(())
            })?;
        }
        let digest = writer.finish();
        if roots.len() != selected {
            metadata = ToolchainMetadata::MissingPayloadRoot(digest);
            return Err(WitnessError::Unsupported);
        }
        metadata = ToolchainMetadata::BoundPayloadRoots(digest);

        let Some(loan) = payload_work_loan else {
            payload_phase = "shared_payload_unproved";
            return Err(WitnessError::Unsupported);
        };
        let mut prove = |budget: &mut WitnessBudget| {
            let mut observe = |event: WitnessObservation<'_>| match event {
                WitnessObservation::Phase(phase, balance) => {
                    payload_phase = phase;
                    payload_entry = Some(balance);
                }
                WitnessObservation::OriginalRefusal(refusal) => original_refusal = Some(refusal),
                WitnessObservation::OriginalBodyRefusal { definition, kind } => {
                    first_unproved.get_or_insert(("definition", definition, kind));
                }
                _ => {}
            };
            if let Some(verify_file) = verify_file.as_deref_mut() {
                return observe_compact_sealed_file_graph_with_configured_callables(
                    &roots,
                    budget,
                    DESCRIPTORS,
                    DESCRIPTORS,
                    SCRATCH - root_bytes,
                    verify_file,
                    |owner, budget, scratch| {
                        match owner.domain() {
                            FunctionOwnerDomain::BzlLoad => {
                                let mut writer = WitnessWriter::new(budget, b"slug-action-toolchain-bzl-owner-v1")?;
                                write_configured_bzl_owner(&mut writer, owner)?;
                                Ok(writer.finish())
                            }
                            FunctionOwnerDomain::ConfiguredRule => {
                                // Same nested control quote as the configured
                                // C++ callable owner. The registry retains its
                                // own paid backing throughout this synchronous proof.
                                const CONTROLS: usize = std::mem::size_of::<WitnessBudget>()
                                    + 2 * std::mem::size_of::<WitnessWriter<'static>>()
                                    + std::mem::size_of::<slug_loading_v2::function_owner::BzlWitnessBudget>();
                                let scratch = scratch.checked_sub(CONTROLS).ok_or(WitnessError::Limit)?;
                                budget.charge(1, CONTROLS)?;
                                compact_configured_rule_owner_witness(owner, budget, scratch)
                            }
                            FunctionOwnerDomain::ConfiguredAspect => Err(WitnessError::Unsupported),
                        }
                    },
                    configured_callable_source_witness,
                    &mut observe,
                );
            }
            observe_closed_original_graph_witness(
                &roots, budget, DESCRIPTORS, SCRATCH - root_bytes, &mut observe,
            )
        };
        if loan == 0 {
            return prove(budget);
        }
        let (work, bytes) = budget.remaining();
        let offered_work = work.checked_add(loan).ok_or(WitnessError::Limit)?;
        let mut pooled = WitnessBudget::new(offered_work, bytes);
        let result = prove(&mut pooled);
        let (work_left, bytes_left) = pooled.remaining();
        let work_spent = offered_work - work_left;
        loan_spent = work_spent.saturating_sub(work);
        budget.charge(work_spent - loan_spent, bytes - bytes_left)?;
        result
    })();
    (
        ActionToolchainWitness {
            rows,
            visited_selected: selected,
            metadata,
            payload_phase,
            payload_entry,
            original_refusal,
            first_unproved,
            payload,
        },
        loan_spent,
    )
}

fn write_node_key(
    writer: &mut WitnessWriter<'_>,
    key: &ConfiguredNodeKey,
    configuration: ConfigurationFrame,
) -> Written {
    match key {
        ConfiguredNodeKey::Configured(key) => {
            writer.tag(1)?;
            write_key(writer, key, configuration)
        }
        ConfiguredNodeKey::Null(label) => {
            writer.tag(2)?;
            writer.label(label)
        }
    }
}

fn write_inputs(
    writer: &mut WitnessWriter<'_>,
    input: &InputValidity,
    configuration: ConfigurationFrame,
    phase: &mut impl FnMut(&'static str, (usize, usize)),
    mixed_phase: &mut impl FnMut(WitnessObservation<'_>),
    locate_refusal: bool,
    #[cfg(feature = "native-probe-observer")] mut callable_refusal: Option<
        &mut Option<(usize, BzlOwnerBudgetRefusal)>,
    >,
) -> Written {
    let InputValidity {
        implementation,
        callables,
        dependencies,
        configured_attributes,
        resolved_attributes,
        exec_groups,
        platform_cpu,
        workspace_status,
        runfiles_packages,
        cc_context,
        native_values,
        imports: _,
        retained_owners: _,
        shape: _,
        _original_heaps: _,
    } = input;
    phase("implementation", writer.budget().remaining());
    write_configured_rule_implementation(writer, implementation)?;
    phase("callable", writer.budget().remaining());
    let subrules = implementation.attached_subrule_count();
    if callables.len() != subrules.checked_add(1).ok_or(WitnessError::Limit)? {
        return Err(if subrules == 0 {
            WitnessError::Unsupported
        } else {
            WitnessError::Invalid
        });
    }
    // The outer writer's tag/count/bytes frames charge 2/9/(9+len)
    // bytes and one work unit. A rejected outer charge leaves both intact.
    macro_rules! callable_frame {
        ($slot:expr, $component:literal, $size:expr, $write:expr) => {{
            let result = $write;
            #[cfg(feature = "native-probe-observer")]
            if result == Err(WitnessError::Limit)
                && let Some(refusal) = callable_refusal.as_deref_mut()
            {
                let (work, bytes) = writer.budget().remaining();
                *refusal = Some((
                    $slot,
                    BzlOwnerBudgetRefusal {
                        component: $component,
                        available: [work, bytes],
                        requested: [1, $size],
                    },
                ));
            }
            result?;
        }};
    }
    if subrules != 0 {
        callable_frame!(2, "callable_count", 9, writer.count(callables.len()));
    }
    // Loading pairs definition/callable rows in owner order. Analysis
    // records the original rule Def first, followed by those same Defs.
    for (_slot, callable) in callables.iter().enumerate() {
        #[cfg(feature = "native-probe-observer")]
        if let Some(refusal) = callable_refusal.as_deref_mut() {
            let owner = callable.symbol.owner();
            let (result, failed) = match configuration {
                ConfigurationFrame::CanonicalBytes => {
                    observe_canonical_configured_bzl_owner(writer, owner)
                }
                ConfigurationFrame::Projection => {
                    observe_compact_configured_bzl_owner(writer, owner)
                }
            };
            *refusal = failed.map(|failed| (_slot, failed));
            result?;
        } else {
            configuration.write_callable_owner(writer, callable.symbol.owner())?;
        }
        #[cfg(not(feature = "native-probe-observer"))]
        configuration.write_callable_owner(writer, callable.symbol.owner())?;
        let local;
        let (tag, symbol) = match callable.symbol.name() {
            FunctionSymbolName::Local(ordinal) => {
                local = ordinal.to_be_bytes();
                (0, local.as_slice())
            }
            FunctionSymbolName::Exported(name) => (1, name.as_bytes()),
        };
        callable_frame!(_slot, "symbol_tag", 2, writer.tag(tag));
        callable_frame!(
            _slot,
            "symbol_name",
            symbol.len().saturating_add(9),
            writer.bytes(symbol)
        );
        callable_frame!(
            _slot,
            "creation_ordinal",
            17,
            writer.bytes(&callable.creation_ordinal.to_be_bytes())
        );
    }

    phase("attributes", writer.budget().remaining());
    writer.count(configured_attributes.len())?;
    for attribute in configured_attributes {
        let ConfiguredAttributeMetadata {
            owner,
            user_name,
            executable,
        } = attribute;
        optional(writer, owner.as_deref(), |writer, owner| {
            writer.label(owner.defining_label())?;
            writer.text(owner.exported_name())
        })?;
        optional(writer, user_name.as_deref(), |writer, name| {
            writer.text(name)
        })?;
        writer.tag(u8::from(*executable))?;
    }
    writer.count(resolved_attributes.len())?;
    for attribute in resolved_attributes {
        let ResolvedAttributeMetadata {
            declaration,
            kind,
            sequence,
            value,
        } = attribute;
        writer.text(declaration)?;
        write_attribute_kind(writer, *kind)?;
        writer.tag(u8::from(*sequence))?;
        write_coerced_attribute(writer, value)?;
    }

    write_exec_groups(writer, exec_groups, configuration, phase)?;
    phase("platform_runfiles", writer.budget().remaining());
    writer.text(platform_cpu)?;
    for artifact in [workspace_status.stable(), workspace_status.volatile()] {
        writer.tag(match artifact.kind() {
            WorkspaceStatusArtifactKind::Stable => 0,
            WorkspaceStatusArtifactKind::Volatile => 1,
        })?;
        writer.bytes(
            artifact
                .root()
                .workspace()
                .as_path()
                .as_os_str()
                .as_encoded_bytes(),
        )?;
    }
    write_runfiles(writer, runfiles_packages, 0)?;
    optional(
        writer,
        cc_context.owner_configuration(),
        |writer, config| configuration.write(writer, config),
    )?;
    optional(writer, cc_context.owner_features(), |writer, features| {
        for values in [features.enabled(), features.disabled()] {
            writer.count(values.len())?;
            for value in values {
                writer.text(value)?;
            }
        }
        Ok(())
    })?;
    phase("default_context", writer.budget().remaining());
    write_action_context(
        writer,
        cc_context.owner_default_execution(),
        configuration,
        |balance| phase("default_toolchain", balance),
    )?;

    phase("dependency_metadata", writer.budget().remaining());
    writer.count(dependencies.len())?;
    let mut mixed = 0;
    for dependency in dependencies {
        let DependencyValidity {
            key,
            repr_kind,
            alias,
            providers,
            attribute,
            filtered,
            executable: _,
        } = dependency;
        mixed += usize::from(providers.requires_original_witness());
        write_node_key(writer, key, configuration)?;
        writer.tag(match repr_kind {
            AnalysisTargetReprKind::Unclassified => 0,
            AnalysisTargetReprKind::Rule => 1,
            AnalysisTargetReprKind::SourceFile => 2,
            AnalysisTargetReprKind::GeneratedFile => 3,
            AnalysisTargetReprKind::Unknown => 4,
            AnalysisTargetReprKind::Alias => 5,
        })?;
        optional(writer, alias.as_deref(), |writer, label| {
            writer.label(label)
        })?;
        writer.text(attribute)?;
        writer.tag(u8::from(*filtered))?;
    }
    let rows = dependencies
        .iter()
        .map(|row| (&row.providers, row.executable.as_ref()));
    if mixed == 0 {
        phase("source_values", writer.budget().remaining());
        write_source_dependency_values(writer, rows, native_values)
    } else {
        phase("mixed_values", writer.budget().remaining());
        write_mixed_source_dependency_values_at(
            writer,
            rows,
            native_values,
            mixed,
            MIXED_DESCRIPTOR_LIMIT,
            MIXED_SCRATCH_BYTES,
            locate_refusal,
            matches!(configuration, ConfigurationFrame::Projection),
            mixed_phase,
        )
    }
}

fn write_group(writer: &mut WitnessWriter<'_>, group: &ConfiguredExecGroup) -> Written {
    match group {
        ConfiguredExecGroup::Default => writer.tag(0),
        ConfiguredExecGroup::Named(name) => {
            writer.tag(1)?;
            writer.text(name)
        }
        ConfiguredExecGroup::Automatic(label) => {
            writer.tag(2)?;
            writer.label(label)
        }
    }
}

fn write_requirements(
    writer: &mut WitnessWriter<'_>,
    values: &[slug_loading_v2::package::ToolchainTypeRequirement],
) -> Written {
    writer.count(values.len())?;
    for value in values {
        writer.label(value.label())?;
        writer.tag(u8::from(value.mandatory()))?;
    }
    Ok(())
}

fn write_exec_groups(
    writer: &mut WitnessWriter<'_>,
    groups: &ConfiguredExecGroupCollection,
    configuration: ConfigurationFrame,
    phase: &mut impl FnMut(&'static str, (usize, usize)),
) -> Written {
    phase("group_topology", writer.budget().remaining());
    if groups.toolchain_topology().toolchain().is_some() {
        phase("topology_toolchain", writer.budget().remaining());
        return Err(WitnessError::Unsupported);
    }
    writer.count(groups.rows().len())?;
    for row in groups.rows() {
        write_group(writer, row.identity())?;
        write_requirements(writer, row.requirements())?;
        writer.count(row.constraints().len())?;
        for label in row.constraints() {
            writer.label(label)?;
        }
        phase("group_context", writer.budget().remaining());
        write_action_context(writer, row.action_context(), configuration, |balance| {
            phase("group_toolchain", balance)
        })?;
        phase("group_topology", writer.budget().remaining());
        writer.count(row.owner_runfiles_packages().len())?;
        for closure in row.owner_runfiles_packages() {
            write_node_key(writer, closure.owner_key(), configuration)?;
            write_runfiles(writer, closure.owner_packages(), 0)?;
        }
    }
    write_requirements(writer, groups.default_declared_requirements())?;
    let topology = groups.toolchain_topology();
    writer.count(topology.candidate_execution_platforms().len())?;
    for platform in topology.candidate_execution_platforms() {
        write_key(writer, platform, configuration)?;
    }
    optional(
        writer,
        topology.known_preferred_execution_platform(),
        |writer, platform| write_key(writer, platform, configuration),
    )?;
    writer.tag(u8::from(groups.use_auto_exec_groups()))
}

fn write_platform_fact(writer: &mut WitnessWriter<'_>, fact: &PlatformSemanticFact) -> Written {
    let PlatformSemanticFact {
        exec_properties,
        missing_toolchain_error,
    } = fact;
    writer.count(exec_properties.len())?;
    for (key, value) in &**exec_properties {
        writer.text(key)?;
        writer.text(value)?;
    }
    optional(
        writer,
        missing_toolchain_error.as_deref(),
        |writer, error| writer.text(error),
    )
}

fn write_action_context(
    writer: &mut WitnessWriter<'_>,
    action: &ConfiguredActionOwnerContext,
    configuration: ConfigurationFrame,
    on_toolchain_refusal: impl FnOnce((usize, usize)),
) -> Written {
    if action.toolchain().is_some() {
        on_toolchain_refusal(writer.budget().remaining());
        return Err(WitnessError::Unsupported);
    }
    write_key(writer, action.owner(), configuration)?;
    write_group(writer, action.exec_group())?;
    optional(writer, action.execution_platform(), |writer, key| {
        write_key(writer, key, configuration)
    })?;
    optional(writer, action.platform_fact(), write_platform_fact)?;
    optional(writer, action.raw_platform_fact(), write_platform_fact)?;
    writer.count(action.platform_constraints().len())?;
    for constraint in action.platform_constraints() {
        write_key(writer, constraint.constraint_value(), configuration)?;
        write_key(writer, constraint.constraint_setting(), configuration)?;
        optional(
            writer,
            constraint.default_constraint_value(),
            |writer, label| writer.label(label),
        )?;
    }
    writer.tag(match action.aspect() {
        ConfiguredActionAspectProvenance::Absent => 0,
    })
}

fn write_runfiles(
    writer: &mut WitnessWriter<'_>,
    packages: &RunfilesPackageDepset,
    depth: usize,
) -> Written {
    if depth > slug_build_api_v2::callable_graph::CALLABLE_GRAPH_DEPTH_LIMIT {
        return Err(WitnessError::Limit);
    }
    writer.tag(match packages.order() {
        DepsetOrder::Default => 0,
        DepsetOrder::Postorder => 1,
        DepsetOrder::Preorder => 2,
        DepsetOrder::Topological => 3,
    })?;
    writer.count(packages.depth())?;
    let rows = packages.successors();
    writer.count(rows.len())?;
    for row in rows {
        match row {
            DepsetSuccessor::Direct(row) => {
                writer.tag(1)?;
                writer.text(row.package().repo().as_str())?;
                writer.text(row.package().package().as_str())?;
                let mapping = row.mapping();
                writer.count(mapping.entries().len())?;
                for (apparent, canonical) in mapping.entries() {
                    writer.text(apparent.as_str())?;
                    writer.text(canonical.as_str())?;
                }
                optional(writer, mapping.compact_group(), |writer, group| {
                    writer.text(group)
                })?;
            }
            DepsetSuccessor::Transitive(child) => {
                writer.tag(2)?;
                write_runfiles(writer, &child, depth + 1)?;
            }
        }
    }
    Ok(())
}

#[cfg(all(test, feature = "native-probe-observer"))]
#[test]
fn compact_context_commits_equal_configurations_and_ordered_constraint_keys() {
    use std::collections::BTreeMap;

    use slug_configuration_v2::HostPathFlavor;
    use slug_configuration_v2::native::host::{AutoCpuToken, HostConversionInputs};
    use slug_identity_v2::CanonicalLabel;

    use crate::key::ConfigurationKey;
    use crate::result::ConfiguredActionPlatformConstraint;

    let host = |cpu| {
        HostConversionInputs::new(
            Some(cpu),
            Some(HostPathFlavor::Unix),
            None,
            Arc::from([]),
            Arc::from([]),
        )
        .unwrap()
    };
    let target = SlugConfiguration::default_target(&host(AutoCpuToken::K8)).unwrap();
    let exec = || SlugConfiguration::default_exec(&host(AutoCpuToken::K8)).unwrap();
    let first = exec();
    let equal = exec();
    assert_eq!(first, equal);
    assert!(!Arc::ptr_eq(
        first.canonical_bytes_backing(),
        equal.canonical_bytes_backing(),
    ));

    let key = |label: &str, config: &SlugConfiguration| {
        ConfiguredTargetKey::new(
            CanonicalLabel::parse(label).unwrap(),
            ConfigurationKey::from_slug(config.clone()),
        )
    };
    let make = |platform: &SlugConfiguration, constraints: &SlugConfiguration, reverse| {
        let mut rows = vec![
            ConfiguredActionPlatformConstraint::new(
                key("@@//platform:linux", constraints),
                key("@@//platform:os", constraints),
            ),
            ConfiguredActionPlatformConstraint::new(
                key("@@//platform:k8", constraints),
                key("@@//platform:cpu", constraints),
            ),
        ];
        if reverse {
            rows.reverse();
        }
        ConfiguredActionOwnerContext::new(
            key("@@//pkg:toolchain", &target),
            ConfiguredExecGroup::Default,
            key("@@//platform:selected", platform),
            PlatformSemanticFact {
                exec_properties: Arc::new([]),
                missing_toolchain_error: None,
            },
            &BTreeMap::new(),
            &BTreeMap::new(),
            rows,
            None,
            ConfiguredActionAspectProvenance::Absent,
        )
        .unwrap()
    };
    let context = make(&first, &first, false);
    let independent_equal = make(&first, &equal, false);
    let changed = SlugConfiguration::default_exec(&host(AutoCpuToken::Aarch64)).unwrap();

    let write = |context: &ConfiguredActionOwnerContext, encoding, budget: &mut WitnessBudget| {
        let mut writer = WitnessWriter::new(budget, b"test-configured-action-owner")?;
        write_action_context(&mut writer, context, encoding, |_| panic!("no toolchain"))?;
        Ok(writer.finish())
    };
    let ample = || WitnessBudget::new(1024, 1 << 20);
    let compact = ConfigurationFrame::Projection;
    let mut compact_budget = ample();
    let commitment = write(&context, compact, &mut compact_budget).unwrap();
    assert_eq!(
        write(&independent_equal, compact, &mut ample()).unwrap(),
        commitment,
    );
    for context in [make(&first, &first, true), make(&changed, &changed, false)] {
        assert_ne!(write(&context, compact, &mut ample()).unwrap(), commitment);
    }

    let mut legacy_budget = ample();
    let legacy = write(&context, ConfigurationFrame::CanonicalBytes, &mut legacy_budget).unwrap();
    assert_ne!(legacy, commitment);
    let (remaining_visits, remaining_bytes) = compact_budget.remaining();
    assert_eq!(remaining_visits, legacy_budget.remaining().0);
    assert_eq!(
        remaining_bytes - legacy_budget.remaining().1,
        target.canonical_bytes().len() - 40 + 5 * (first.canonical_bytes().len() - 40),
    );
    let (visits, bytes) = (1024 - remaining_visits, (1 << 20) - remaining_bytes);
    assert_eq!(
        write(&context, compact, &mut WitnessBudget::new(visits, bytes)),
        Ok(commitment),
    );
    for (visits, bytes) in [(visits - 1, bytes), (visits, bytes - 1)] {
        assert_eq!(
            write(&context, compact, &mut WitnessBudget::new(visits, bytes)),
            Err(WitnessError::Limit),
        );
    }
}
