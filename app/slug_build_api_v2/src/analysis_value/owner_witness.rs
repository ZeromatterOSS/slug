//! Bounded canonical preimages for configured owner equality witnesses.

use std::sync::Arc;

use dupe::Dupe;
use sha2::Digest;
use sha2::Sha256;
use slug_configuration_v2::SlugConfiguration;
use slug_configuration_v2::SlugConfigurationProjection;
use slug_identity_v2::CanonicalLabel;
use starlark_map::Hashed;
use starlark_map::small_map::BoundedMapError;
use starlark_map::small_map::SmallMap;

use super::AnalysisValueData;
use crate::ActionOutputKind;
use crate::ActionOutputMetadata;
use crate::AnalysisArtifact;
use crate::AnalysisConfiguredTargetKey;
use crate::AnalysisDepset;
use crate::AnalysisDepsetSuccessor;
use crate::AnalysisTargetReprKind;
use crate::AnalysisValue;
use crate::AnalysisValueType;
use crate::CallableParameterMode;
use crate::CallableSourceAuthority;
use crate::DefaultInfo;
use crate::FilesToRunProvider;
use crate::OutputGroupInfo;
use crate::OwnerDependencyProviderWitnesses;
use crate::PackageSpecificationInfo;
use crate::ProviderCollection;
use crate::ProviderIdentity;
use crate::ProviderValue;
use crate::RetainedArgsInputs;
use crate::RetainedArgsMapper;
use crate::RetainedRunfiles;
use crate::RunfilesConflictPolicy;
use crate::package_specification::receipt as package_receipt;
use crate::providers::OwnerProviderWitness;
use crate::published_value::FunctionEvaluationOwner;
use crate::published_value::FunctionOwnerDomain;
use crate::published_value::FunctionSymbolName;
use crate::published_value::OriginalLocator;
use crate::published_value::OriginalReplayProgress;
use crate::published_value::PublishedNode;
use crate::published_value::PublishedParameterRequirement;
use crate::published_value::PublishedScalar;
use crate::published_value::PublishedValueRef;
use crate::published_value::closed_original_graph_witness_at;

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum WitnessError {
    Limit,
    Unsupported,
    Invalid,
}

type Result<T = ()> = std::result::Result<T, WitnessError>;

/// A phase balance or the exact refused debit from an original-slot lookup.
#[doc(hidden)]
#[derive(Clone, Copy)]
pub enum WitnessObservation<'a> {
    Phase(&'static str, (usize, usize)),
    OriginalRefusal(OriginalChargeRefusal),
    OriginalBodyRefusal { definition: usize, kind: &'static str },
    OriginalLocator(Option<(&'a OriginalLocator, &'a ProviderIdentity)>),
}

#[doc(hidden)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OriginalChargeRefusal {
    pub site: &'static str,
    pub available: [usize; 2],
    pub requested: [usize; 2],
    pub prefix_progress: Option<OriginalReplayProgress>,
}

/// The optional caller accounts for this debit even when a proof refuses.
pub struct WitnessBudget {
    work: usize,
    bytes: usize,
    scratch: Option<usize>,
}

impl WitnessBudget {
    pub fn new(work: usize, bytes: usize) -> Self {
        Self { work, bytes, scratch: None }
    }

    /// Also constrain the native backing allocations charged inside this proof.
    #[doc(hidden)]
    pub fn limit_scratch(&mut self, bytes: usize) {
        self.scratch = Some(self.scratch.map_or(bytes, |existing| existing.min(bytes)));
    }

    /// A nested complete digest owns no retained scratch after it returns.
    /// Reclaim only the temporary physical allowance, never work or proof bytes.
    pub(crate) fn with_scratch_limit(
        &mut self, bytes: usize, prove: impl FnOnce(&mut Self, usize) -> Result<[u8; 32]>,
    ) -> Result<[u8; 32]> {
        let saved = self.scratch;
        let effective = saved.map_or(bytes, |prior| prior.min(bytes));
        self.scratch = Some(effective);
        let result = prove(self, effective);
        self.scratch = saved;
        result
    }

    fn charge_scratch(&mut self, work: usize, bytes: usize) -> Result {
        let remaining = self.scratch
            .map(|remaining| remaining.checked_sub(bytes).ok_or(WitnessError::Limit))
            .transpose()?;
        self.charge(work, bytes)?;
        self.scratch = remaining;
        Ok(())
    }

    pub fn remaining(&self) -> (usize, usize) {
        (self.work, self.bytes)
    }

    pub fn charge(&mut self, work: usize, bytes: usize) -> Result {
        let work = self.work.checked_sub(work).ok_or(WitnessError::Limit)?;
        let bytes = self.bytes.checked_sub(bytes).ok_or(WitnessError::Limit)?;
        self.work = work;
        self.bytes = bytes;
        Ok(())
    }
}

/// Writes a schema-owned preimage without storing its encoded bytes.
pub struct WitnessWriter<'a> {
    hash: Sha256,
    budget: &'a mut WitnessBudget,
    compact_native_configurations: bool,
}

impl<'a> WitnessWriter<'a> {
    pub fn new(budget: &'a mut WitnessBudget, domain: &[u8]) -> Result<Self> {
        let mut writer = Self {
            hash: Sha256::new(),
            budget,
            compact_native_configurations: false,
        };
        writer.bytes(domain)?;
        Ok(writer)
    }

    /// Start a versioned proof using exact-byte commitments for native configuration fields.
    #[doc(hidden)]
    pub fn new_with_native_configuration_commitments(
        budget: &'a mut WitnessBudget,
        domain: &[u8],
    ) -> Result<Self> {
        let mut writer = Self::new(budget, domain)?;
        writer.compact_native_configurations = true;
        Ok(writer)
    }

    fn frame(&mut self, prefix: &[u8], data: &[u8]) -> Result {
        let size = prefix
            .len()
            .checked_add(data.len())
            .ok_or(WitnessError::Limit)?;
        self.budget.charge(1, size)?;
        self.hash.update(prefix);
        self.hash.update(data);
        Ok(())
    }

    pub fn tag(&mut self, tag: u8) -> Result {
        self.frame(&[1, tag], &[])
    }

    pub fn count(&mut self, count: usize) -> Result {
        let count = u64::try_from(count).map_err(|_| WitnessError::Limit)?;
        self.frame(&[2], &count.to_be_bytes())
    }

    pub fn bytes(&mut self, data: &[u8]) -> Result {
        let length = u64::try_from(data.len()).map_err(|_| WitnessError::Limit)?;
        let mut prefix = [3; 9];
        prefix[1..].copy_from_slice(&length.to_be_bytes());
        self.frame(&prefix, data)
    }

    pub fn text(&mut self, text: &str) -> Result {
        self.bytes(text.as_bytes())
    }

    pub fn label(&mut self, label: &CanonicalLabel) -> Result {
        self.text(label.package().repo().as_str())?;
        self.text(label.package().package().as_str())?;
        self.text(label.target().as_str())?;
        self.tag(u8::from(label.mapping_id().is_some()))?;
        if let Some(mapping) = label.mapping_id() {
            self.text(mapping.as_str())?;
        }
        Ok(())
    }

    pub fn budget(&mut self) -> &mut WitnessBudget {
        self.budget
    }

    pub fn child(&mut self, prove: impl FnOnce(&mut WitnessBudget) -> Result<[u8; 32]>) -> Result {
        let digest = prove(self.budget)?;
        self.bytes(&digest)
    }

    pub fn finish(self) -> [u8; 32] {
        self.hash.finalize().into()
    }
}

/// Certify the first closed authored mapper shape without invoking Starlark.
/// The producer callbacks authenticate the exact nested equality terms and
/// spend this same frame's budget before the digest can commit.
#[doc(hidden)]
pub fn write_closed_sequence_mapper(
    writer: &mut WitnessWriter<'_>,
    inputs: &RetainedArgsInputs,
    mapper: &RetainedArgsMapper,
    owner: impl FnOnce(&FunctionEvaluationOwner, &mut WitnessBudget) -> Result<[u8; 32]>,
    source: impl FnOnce(&CallableSourceAuthority, &mut WitnessBudget) -> Result<[u8; 32]>,
) -> Result {
    writer.budget().charge(1, 0)?;
    let RetainedArgsInputs::Sequence(values) = inputs else {
        return Err(WitnessError::Unsupported);
    };
    let [value] = values.as_ref() else {
        return Err(WitnessError::Unsupported);
    };
    let callable = mapper.published_callable();
    let PublishedNode::Function(function) = callable.node() else {
        return Err(WitnessError::Unsupported);
    };
    let FunctionSymbolName::Local(ordinal) = function.symbol.name() else {
        return Err(WitnessError::Unsupported);
    };
    let [parameter] = function.parameters.as_ref() else {
        return Err(WitnessError::Unsupported);
    };
    if function.symbol.owner().domain() != FunctionOwnerDomain::ConfiguredRule
        || parameter.requirement != PublishedParameterRequirement::Required
        || parameter.annotation.is_some()
        || function.return_annotation.is_some()
        || !function.capture_names.is_empty()
        || !function.code.globals.is_empty()
    {
        return Err(WitnessError::Unsupported);
    }
    for edges in [function.captures, function.code.dependencies] {
        if !callable
            .arena()
            .edges(edges)
            .map_err(|_| WitnessError::Invalid)?
            .is_empty()
        {
            return Err(WitnessError::Unsupported);
        }
    }
    let mode = match parameter.mode {
        CallableParameterMode::PositionalOnly => 0,
        CallableParameterMode::PositionalOrNamed => 1,
        _ => return Err(WitnessError::Unsupported),
    };

    let anchor = |reference: &PublishedValueRef| {
        reference
            .original_slot()
            .and_then(|slot| reference.arena().originals().anchored_occurrence(slot))
            .ok_or(WitnessError::Unsupported)
    };
    writer.budget().charge(1, 0)?;
    let callback_occurrence = anchor(callable)?;
    // Within this admitted sequence there are at most two occurrences. An
    // originated literal may be synthetic or frozen, but it must be proven
    // distinct from the callable's frozen original. There are no body edges.
    match value.0.as_ref() {
        AnalysisValueData::String(text) => {
            writer.tag(0)?;
            writer.text(text)?;
        }
        AnalysisValueData::Published { original, .. } => {
            let PublishedNode::Leaf(leaf) = original.node() else {
                return Err(WitnessError::Unsupported);
            };
            let Some(PublishedScalar::String(text)) = leaf.scalar() else {
                return Err(WitnessError::Unsupported);
            };
            if original.original_slot().is_some() {
                writer.budget().charge(1, 0)?;
                if anchor(original)? == callback_occurrence {
                    return Err(WitnessError::Invalid);
                }
            }
            writer.tag(1)?;
            writer.text(text)?;
        }
        _ => return Err(WitnessError::Unsupported),
    }
    writer.child(|budget| owner(function.symbol.owner(), budget))?;
    writer.bytes(&ordinal.to_be_bytes())?;
    writer.child(|budget| source(&function.code.source, budget))?;
    writer.text(&function.code.name)?;
    writer.count(function.code.definition.start as usize)?;
    writer.count(function.code.definition.end as usize)?;
    writer.tag(mode)?;
    writer.text(&parameter.name)
}

#[derive(Clone, Copy, Dupe, Eq, PartialEq, Hash)]
enum Key {
    DepsetOccurrence(usize),
    DepsetNode((usize, u32)),
    RunfilesSymlinks((usize, u32)),
}

fn map_error(error: BoundedMapError<WitnessError>) -> WitnessError {
    match error {
        BoundedMapError::Operation(error) => error,
        BoundedMapError::RowCountMismatch => WitnessError::Invalid,
        _ => WitnessError::Limit,
    }
}

type DependencyRow<'a> = (
    &'a OwnerDependencyProviderWitnesses,
    Option<&'a FilesToRunProvider>,
);

/// Mirrors the admitted slice of `publication_eq_owner_dependency_inputs`.
/// The producer owns all borrowed provider/tree/native guards until this walk
/// returns. No pointer or layout detail enters the witness.
#[doc(hidden)]
pub fn write_source_dependency_values<'a>(
    writer: &mut WitnessWriter<'_>,
    dependencies: impl ExactSizeIterator<
        Item = (&'a OwnerDependencyProviderWitnesses, Option<&'a FilesToRunProvider>),
    >,
    native_values: &AnalysisValue,
) -> Result {
    write_dependency_values(writer, dependencies, native_values, None, &mut |_| {})
}

/// A mixed dependency may contain one user provider original with native
/// DefaultInfo and OutputGroupInfo. One closed graph covers all mixed roots. Native rows,
/// executable values and the tuple continue to share a single native walk.
/// The producer supplies the mixed count from its ordered metadata pass.
/// The writer checks that exact count before publishing the graph witness.
#[doc(hidden)]
pub fn write_mixed_source_dependency_values<'a>(
    writer: &mut WitnessWriter<'_>,
    dependencies: impl ExactSizeIterator<
        Item = (&'a OwnerDependencyProviderWitnesses, Option<&'a FilesToRunProvider>),
    >,
    native_values: &AnalysisValue,
    count: usize,
    descriptors: usize,
    scratch_bytes: usize,
) -> Result {
    write_mixed_source_dependency_values_at(
        writer,
        dependencies,
        native_values,
        count,
        descriptors,
        scratch_bytes,
        false,
        false,
        &mut |_| {},
    )
}

/// Observe the existing shared budget at the entry to each mixed proof phase.
#[doc(hidden)]
pub fn write_mixed_source_dependency_values_at<'a>(
    writer: &mut WitnessWriter<'_>,
    dependencies: impl ExactSizeIterator<
        Item = (
            &'a OwnerDependencyProviderWitnesses,
            Option<&'a FilesToRunProvider>,
        ),
    >,
    native_values: &AnalysisValue,
    count: usize,
    descriptors: usize,
    scratch_bytes: usize,
    locate_refusal: bool,
    progressive: bool,
    phase: &mut impl FnMut(WitnessObservation<'_>),
) -> Result {
    phase(WitnessObservation::Phase(
        "mixed_root_table",
        writer.budget().remaining(),
    ));
    if count == 0 || count > dependencies.len() {
        return Err(WitnessError::Invalid);
    }
    let root_bytes = count
        .checked_mul(std::mem::size_of::<&PublishedValueRef>())
        .and_then(|bytes| bytes.checked_add(std::mem::size_of::<Vec<&PublishedValueRef>>()))
        .ok_or(WitnessError::Limit)?;
    let graph_bytes = scratch_bytes
        .checked_sub(root_bytes)
        .ok_or(WitnessError::Limit)?;
    writer.budget().charge_scratch(1, root_bytes)?;
    let mut roots = Vec::new();
    roots
        .try_reserve_exact(count)
        .map_err(|_| WitnessError::Limit)?;
    if roots.capacity() != count {
        return Err(WitnessError::Limit);
    }
    let graph_scratch = writer.budget().scratch;
    let native = write_dependency_values(writer, dependencies, native_values, Some(&mut roots), phase);
    // The native maps and package scratch are gone. The borrowed roots table
    // stays live and was already charged when taking this physical mark.
    writer.budget().scratch = graph_scratch;
    native?;
    if roots.len() != count {
        return Err(WitnessError::Invalid);
    }
    writer.child(|budget| {
        let graph_bytes = budget.scratch.map_or(graph_bytes, |scratch| scratch.min(graph_bytes));
        let digest =
            closed_original_graph_witness_at(
                &roots, budget, descriptors, graph_bytes, locate_refusal, progressive, phase,
            )?;
        phase(WitnessObservation::Phase(
            "parent_digest",
            budget.remaining(),
        ));
        Ok(digest)
    })
}

fn write_dependency_values<'a>(
    writer: &mut WitnessWriter<'_>,
    dependencies: impl ExactSizeIterator<Item = DependencyRow<'a>>,
    native_values: &AnalysisValue,
    mut roots: Option<&mut Vec<&'a PublishedValueRef>>,
    phase: &mut impl FnMut(WitnessObservation<'_>),
) -> Result {
    phase(WitnessObservation::Phase(
        "native_rows",
        writer.budget().remaining(),
    ));
    let mut values = SourceValues {
        writer,
        aliases: SmallMap::new(),
        configuration_hashes: SmallMap::new(),
    };
    let len = dependencies.len();
    values.writer.count(len)?;
    let mut seen = 0;
    for (providers, executable) in dependencies {
        if seen == len {
            return Err(WitnessError::Invalid);
        }
        seen += 1;
        if let Some(providers) = providers.native_for_witness() {
            values.native_providers(providers)?;
        } else {
            let roots = roots.as_mut().ok_or(WitnessError::Unsupported)?;
            if roots.len() == roots.capacity() {
                return Err(WitnessError::Invalid);
            }
            roots.push(values.mixed_source_provider(providers)?);
        }
        values.writer.tag(u8::from(executable.is_some()))?;
        if let Some(executable) = executable {
            values.files_to_run(executable)?;
        }
    }
    if seen != len {
        return Err(WitnessError::Invalid);
    }
    phase(WitnessObservation::Phase(
        "native_tuple",
        values.writer.budget().remaining(),
    ));
    let AnalysisValueData::Tuple(tuple) = native_values.0.as_ref() else {
        return Err(WitnessError::Unsupported);
    };
    // The tuple is the private synthetic equality envelope. Its children
    // cannot refer to itself. No nested native containers are admitted here.
    values.writer.count(tuple.len())?;
    for value in &**tuple {
        values.native_value(value)?;
    }
    Ok(())
}

type ConfigurationBacking = (usize, usize);
type RetainedConfigurationHash = (Arc<[u8]>, [u8; 32]);
type ConfigurationHashes = SmallMap<ConfigurationBacking, RetainedConfigurationHash>;

/// Fixed storage for exact commitments in a single compact sealed File graph.
pub(crate) struct CompactFileConfigurations(ConfigurationHashes);

impl CompactFileConfigurations {
    const ROWS: usize = 16;

    pub(crate) fn reserve(
        controls: usize,
        budget: &mut WitnessBudget,
        scratch: &mut usize,
    ) -> Result<Self> {
        let backing = ConfigurationHashes::storage_bytes_for_capacity(Self::ROWS)
            .ok_or(WitnessError::Limit)?;
        let quote = backing.checked_add(controls).ok_or(WitnessError::Limit)?;
        let available = budget.scratch.map_or(*scratch, |limit| limit.min(*scratch));
        let left = available.checked_sub(quote).ok_or(WitnessError::Limit)?;
        let hashes = ConfigurationHashes::try_with_capacity_bounded(
            Self::ROWS,
            &mut |work, bytes| {
                if bytes != backing {
                    return Err(WitnessError::Invalid);
                }
                budget.charge(work + 1, quote)
            },
        )
        .map_err(map_error)?;
        if hashes.capacity() != Self::ROWS {
            return Err(WitnessError::Limit);
        }
        *scratch = left;
        Ok(Self(hashes))
    }

    pub(crate) fn write(
        &mut self,
        writer: &mut WitnessWriter<'_>,
        bytes: &Arc<[u8]>,
        native: Option<&SlugConfiguration>,
    ) -> Result {
        SourceValues::write_configuration_commitment(writer, &mut self.0, bytes, native, Some(Self::ROWS))
    }
}


struct SourceValues<'a, 'b> {
    writer: &'a mut WitnessWriter<'b>,
    aliases: SmallMap<Key, usize>,
    configuration_hashes: ConfigurationHashes,
}

impl SourceValues<'_, '_> {
    fn native_providers(&mut self, providers: &ProviderCollection) -> Result {
        match providers.len() {
            0 => self.writer.tag(0),
            1 => match providers.iter().next().map(|(_, value)| value) {
                Some(ProviderValue::DefaultInfo(default)) => {
                    self.writer.tag(1)?;
                    self.default_info(default)
                }
                Some(ProviderValue::PackageSpecificationInfo(info)) => {
                    self.writer.tag(5)?;
                    self.package_specification(info)
                }
                _ => Err(WitnessError::Unsupported),
            },
            count @ (2 | 3) => {
                let default = providers.default_info().ok_or(WitnessError::Unsupported)?;
                let groups = providers
                    .output_group_info()
                    .ok_or(WitnessError::Unsupported)?;
                if count == 3 {
                    self.writer.tag(4)?;
                    let coverage = providers
                        .get(&ProviderIdentity::builtin("InstrumentedFilesInfo"))
                        .ok_or(WitnessError::Unsupported)?;
                    self.empty_instrumentation(coverage)?;
                } else {
                    self.writer.tag(3)?;
                }
                self.default_info(default)?;
                self.output_groups(groups)
            }
            _ => Err(WitnessError::Unsupported),
        }
    }

    fn package_specification(&mut self, info: &PackageSpecificationInfo) -> Result {
        // Publication Eq treats this provider by value. The existing codec
        // covers the ordered include body and unordered exact package sets.
        self.writer
            .budget()
            .charge_scratch(1, package_receipt::SCRATCH_BYTES)?;
        let offered = self
            .writer
            .budget()
            .remaining()
            .0
            .min(package_receipt::WORK_BYTES);
        let mut work = offered;
        let mut storage = [0; package_receipt::MAX_BODY_BYTES];
        let body = package_receipt::encode(info, &mut storage, &mut work);
        self.writer.budget().charge(offered - work, 0)?;
        self.writer.bytes(body.ok_or(WitnessError::Limit)?)
    }

    fn mixed_source_provider<'a>(
        &mut self,
        providers: &'a OwnerDependencyProviderWitnesses,
    ) -> Result<&'a PublishedValueRef> {
        let rows = providers.mixed_for_witness().ok_or(WitnessError::Invalid)?;
        if !(1..=3).contains(&rows.len()) {
            return Err(WitnessError::Unsupported);
        }
        let (mut default, mut groups, mut original) = (None, None, None);
        for (identity, row) in rows.iter() {
            self.writer.budget().charge(1, 0)?;
            match (identity, row) {
                (ProviderIdentity::User(id), OwnerProviderWitness::Projected(value))
                    if original.is_none() =>
                {
                    let PublishedNode::Provider(provider) = value.node() else {
                        return Err(WitnessError::Invalid);
                    };
                    let bytes = id
                        .source_label()
                        .len()
                        .checked_add(id.exported_name().len())
                        .ok_or(WitnessError::Limit)?;
                    self.writer.budget().charge(1, bytes)?;
                    if provider.identity.as_ref() != identity {
                        return Err(WitnessError::Invalid);
                    }
                    original = Some(value);
                }
                (identity, OwnerProviderWitness::Native(ProviderValue::DefaultInfo(info)))
                    if identity.is_builtin("DefaultInfo") =>
                {
                    default = Some(info)
                }
                (identity, OwnerProviderWitness::Native(ProviderValue::OutputGroupInfo(info)))
                    if identity.is_builtin("OutputGroupInfo") =>
                {
                    groups = Some(info);
                }
                _ => return Err(WitnessError::Unsupported),
            }
        }
        let original = original.ok_or(WitnessError::Unsupported)?;
        // Fixed canonical order for this admitted map shape, independent of
        // insertion. The user identity and body are in the joint graph root.
        self.writer.tag(2)?;
        self.writer
            .tag(u8::from(default.is_some()) | (u8::from(groups.is_some()) << 1))?;
        if let Some(info) = default {
            self.default_info(info)?;
        }
        if let Some(groups) = groups {
            self.output_groups(groups)?;
        }
        Ok(original)
    }

    fn empty_instrumentation(&mut self, value: &ProviderValue) -> Result {
        let ProviderValue::Occurrence(provider) = value else {
            return Err(WitnessError::Unsupported);
        };
        if provider.original_origin().is_some()
            || provider.files_to_run().is_some()
            || provider.has_schema()
            || provider.fields().len() != 2
        {
            return Err(WitnessError::Unsupported);
        }
        for name in ["instrumented_files", "metadata_files"] {
            let value = provider
                .fields()
                .get(name)
                .ok_or(WitnessError::Unsupported)?;
            let AnalysisValueData::Depset(files) = value.0.as_ref() else {
                return Err(WitnessError::Unsupported);
            };
            if !files.is_empty() {
                return Err(WitnessError::Unsupported);
            }
            self.depset(files)?;
        }
        Ok(())
    }

    fn output_groups(&mut self, info: &OutputGroupInfo) -> Result {
        // OutputGroupInfo is constructed in UTF-16 key order.
        self.writer.count(info.groups().len())?;
        for (name, files) in info.groups().iter() {
            self.writer.text(name)?;
            self.depset(files)?;
        }
        Ok(())
    }

    fn ordinal(&mut self, key: Key) -> Result<bool> {
        self.writer.budget().charge(1, 0)?;
        let key = Hashed::new(key);
        let mut charge = |work, bytes| self.writer.budget().charge_scratch(work, bytes);
        let prior = self
            .aliases
            .get_hashed_bounded(
                key.hash(),
                |candidate| Ok(key.key() == candidate),
                &mut charge,
            )
            .map_err(map_error)?
            .copied();
        let (ordinal, fresh) = if let Some(prior) = prior {
            (prior, false)
        } else {
            let ordinal = self.aliases.len();
            self.aliases
                .try_insert_unique_hashed_bounded(key, ordinal, charge)
                .map_err(map_error)?;
            (ordinal, true)
        };
        self.writer.count(ordinal)?;
        Ok(fresh)
    }

    fn write_configuration(
        writer: &mut WitnessWriter<'_>,
        hashes: &mut ConfigurationHashes,
        bytes: &Arc<[u8]>,
        native: Option<&SlugConfiguration>,
    ) -> Result {
        if !writer.compact_native_configurations {
            return writer.bytes(bytes);
        }
        Self::write_configuration_commitment(writer, hashes, bytes, native, None)
    }

    fn write_configuration_commitment(
        writer: &mut WitnessWriter<'_>,
        hashes: &mut ConfigurationHashes,
        bytes: &Arc<[u8]>,
        native: Option<&SlugConfiguration>,
        memo_limit: Option<usize>,
    ) -> Result {
        let digest = match native {
            Some(configuration) if Arc::ptr_eq(bytes, configuration.canonical_bytes_backing()) => {
                *configuration.projection().as_bytes()
            }
            _ => Self::hash_configuration(writer, hashes, bytes, memo_limit)?,
        };
        let length = u64::try_from(bytes.len()).map_err(|_| WitnessError::Limit)?;
        let mut commitment = [0; 40];
        commitment[..8].copy_from_slice(&length.to_be_bytes());
        commitment[8..].copy_from_slice(&digest);
        writer.bytes(&commitment)
    }

    fn hash_configuration(
        writer: &mut WitnessWriter<'_>,
        hashes: &mut ConfigurationHashes,
        bytes: &Arc<[u8]>,
        memo_limit: Option<usize>,
    ) -> Result<[u8; 32]> {
        let key = Hashed::new((bytes.as_ptr() as usize, bytes.len()));
        let mut charge = |work, bytes| {
            if memo_limit.is_some() && bytes != 0 {
                return Err(WitnessError::Limit);
            }
            writer.budget().charge_scratch(work, bytes)
        };
        charge(1, 0)?;
        if let Some((_, digest)) = hashes
            .get_hashed_bounded(
                key.hash(),
                |candidate| Ok(candidate == key.key()),
                &mut charge,
            )
            .map_err(map_error)?
        {
            return Ok(*digest);
        }
        // Read the entire preimage only after paying length-scaled work. Keep
        // the exact backing live so an address cannot be reused in this proof.
        charge(1 + bytes.len().div_ceil(256), 0)?;
        let digest = SlugConfigurationProjection::commitment_for_bytes(bytes);
        if memo_limit.is_none_or(|limit| hashes.len() < limit) {
            hashes
                .try_insert_unique_hashed_bounded(key, (Arc::clone(bytes), digest), charge)
                .map_err(map_error)?;
        }
        Ok(digest)
    }

    fn configured_key(
        &mut self,
        key: &AnalysisConfiguredTargetKey,
        native: Option<&SlugConfiguration>,
    ) -> Result {
        let hashes = &mut self.configuration_hashes;
        write_file_owner(self.writer, key, |writer, bytes| {
            Self::write_configuration(writer, hashes, bytes, native)
        })
    }

    fn artifact(&mut self, artifact: &AnalysisArtifact) -> Result {
        let hashes = &mut self.configuration_hashes;
        write_file_artifact(self.writer, artifact, |writer, bytes, native| {
            Self::write_configuration(writer, hashes, bytes, native)
        })
    }

    fn optional_artifact(&mut self, artifact: Option<&AnalysisArtifact>) -> Result {
        self.writer.tag(u8::from(artifact.is_some()))?;
        if let Some(artifact) = artifact {
            self.artifact(artifact)?;
        }
        Ok(())
    }

    fn direct_file(&mut self, value: &AnalysisValue) -> Result {
        let AnalysisValueData::Artifact(artifact, _) = value.0.as_ref() else {
            return Err(WitnessError::Unsupported);
        };
        self.artifact(artifact)
    }

    fn depset(&mut self, depset: &AnalysisDepset) -> Result {
        self.depset_at_depth(depset, 0)
    }

    fn depset_at_depth(&mut self, depset: &AnalysisDepset, depth: usize) -> Result {
        if depth > crate::callable_graph::CALLABLE_GRAPH_DEPTH_LIMIT {
            return Err(WitnessError::Limit);
        }
        self.ordinal(Key::DepsetOccurrence(
            depset.occurrence().publication_pointer(),
        ))?;
        if !self.ordinal(Key::DepsetNode(depset.pointer()))? {
            return Ok(());
        }
        self.writer.text(depset.order().as_str())?;
        let successors = depset.successors();
        if depset.element_type() == AnalysisValueType::Empty && successors.len() == 0 {
            return self.writer.tag(0);
        }
        if depset.element_type() != AnalysisValueType::Artifact {
            return Err(WitnessError::Unsupported);
        }
        if successors.len() == 1 {
            if let Some(AnalysisDepsetSuccessor::Direct(value)) = depset.successors().next() {
                self.writer.tag(1)?;
                return self.direct_file(value);
            }
        }
        self.writer.tag(2)?;
        self.writer.count(successors.len())?;
        for successor in successors {
            match successor {
                AnalysisDepsetSuccessor::Direct(value) => {
                    self.writer.tag(0)?;
                    self.direct_file(value)?;
                }
                AnalysisDepsetSuccessor::Transitive(child) => {
                    self.writer.tag(1)?;
                    self.depset_at_depth(&child, depth + 1)?;
                }
            }
        }
        Ok(())
    }

    fn runfiles(&mut self, runfiles: &RetainedRunfiles) -> Result {
        self.depset(&runfiles.files)?;
        if runfiles.empty_filenames.successors().len() != 0 {
            return Err(WitnessError::Unsupported);
        }
        for links in [&runfiles.symlinks, &runfiles.root_symlinks] {
            if links.successors().len() != 0 {
                return Err(WitnessError::Unsupported);
            }
            if self.ordinal(Key::RunfilesSymlinks(links.node_key()))? {
                self.writer.text(links.order().as_str())?;
                self.writer.count(links.depth())?;
            }
        }
        self.writer
            .text(runfiles.empty_filenames.order().as_str())?;
        self.writer.count(runfiles.empty_filenames.depth())?;
        self.writer.tag(match runfiles.conflict_policy {
            RunfilesConflictPolicy::Warn => 0,
            RunfilesConflictPolicy::Error => 1,
        })?;
        self.writer.text(&runfiles.repository_prefix)
    }

    fn default_info(&mut self, info: &DefaultInfo) -> Result {
        self.depset(info.files())?;
        self.runfiles(info.default_runfiles())?;
        self.runfiles(info.data_runfiles())?;
        self.optional_artifact(info.executable())?;
        self.files_to_run(info.files_to_run())
    }

    fn files_to_run(&mut self, info: &FilesToRunProvider) -> Result {
        if info.support.is_some() {
            return Err(WitnessError::Unsupported);
        }
        self.depset(info.files())?;
        self.optional_artifact(info.executable())
    }

    fn native_value(&mut self, value: &AnalysisValue) -> Result {
        match value.0.as_ref() {
            AnalysisValueData::None => self.writer.tag(0),
            AnalysisValueData::Boolean(value) => {
                self.writer.tag(1)?;
                self.writer.tag(u8::from(*value))
            }
            AnalysisValueData::String(value) => {
                self.writer.tag(2)?;
                self.writer.text(value)
            }
            AnalysisValueData::Label(value) => {
                self.writer.tag(3)?;
                self.writer.label(value)
            }
            AnalysisValueData::Artifact(artifact, _) => {
                self.writer.tag(4)?;
                self.artifact(artifact)
            }
            AnalysisValueData::Depset(depset) => {
                self.writer.tag(5)?;
                self.depset(depset)
            }
            AnalysisValueData::ConfiguredTarget(target)
                if target.identity().repr_kind() == AnalysisTargetReprKind::Rule =>
            {
                let key = target
                    .identity()
                    .configured()
                    .ok_or(WitnessError::Invalid)?;
                self.writer.tag(6)?;
                self.configured_key(key, None)?;
                // Use the same native alias domain as the original dependency.
                self.native_providers(target.providers())
            }
            _ => Err(WitnessError::Unsupported),
        }
    }
}

fn write_file_owner(
    writer: &mut WitnessWriter<'_>,
    key: &AnalysisConfiguredTargetKey,
    configuration: impl FnOnce(&mut WitnessWriter<'_>, &Arc<[u8]>) -> Result,
) -> Result {
    writer.label(key.label())?;
    configuration(writer, key.configuration_backing())?;
    let platform = key.toolchain_execution_platform();
    writer.tag(u8::from(platform.is_some()))?;
    if let Some(platform) = platform {
        writer.label(platform)?;
    }
    Ok(())
}

/// Write the exact native File body after its caller binds the occurrence.
pub(crate) fn write_file_artifact(
    writer: &mut WitnessWriter<'_>,
    artifact: &AnalysisArtifact,
    configuration: impl FnMut(
        &mut WitnessWriter<'_>,
        &Arc<[u8]>,
        Option<&SlugConfiguration>,
    ) -> Result,
) -> Result {
    match artifact {
        AnalysisArtifact::Source(label) => writer.label(label),
        AnalysisArtifact::Derived { owner, output } => {
            let kind = match output.kind() {
                ActionOutputKind::File => 0,
                ActionOutputKind::Symlink => 1,
                _ => return Err(WitnessError::Unsupported),
            };
            write_derived_file_body(writer, owner, output, kind, configuration)
        }
        AnalysisArtifact::WorkspaceStatus(_) => Err(WitnessError::Unsupported),
    }
}

/// Write only a previously authenticated typed runfiles-tree role.
pub(crate) fn write_support_tree_artifact(
    writer: &mut WitnessWriter<'_>,
    artifact: &AnalysisArtifact,
) -> Result {
    let AnalysisArtifact::Derived { owner, output } = artifact else {
        return Err(WitnessError::Unsupported);
    };
    if output.kind() != ActionOutputKind::RunfilesTree {
        return Err(WitnessError::Unsupported);
    }
    write_derived_file_body(writer, owner, output, 2, |writer, bytes, _| writer.bytes(bytes))
}

fn write_derived_file_body(
    writer: &mut WitnessWriter<'_>,
    owner: &AnalysisConfiguredTargetKey,
    output: &crate::ActionOutput,
    kind: u8,
    mut configuration: impl FnMut(
        &mut WitnessWriter<'_>,
        &Arc<[u8]>,
        Option<&SlugConfiguration>,
    ) -> Result,
) -> Result {
    // Source labels begin with a byte frame, distinct from this tag.
    writer.tag(kind)?;
    let native = output.root().configuration();
    write_file_owner(writer, owner, |writer, bytes| {
        configuration(writer, bytes, Some(native))
    })?;
    configuration(writer, native.canonical_bytes_backing(), Some(native))?;
    writer.text(output.root().path())?;
    writer.text(output.path())?;
    writer.tag(match output.metadata() {
        ActionOutputMetadata::Ordinary => 0,
        ActionOutputMetadata::Constant => 1,
    })
}

#[cfg(test)]
mod tests;
