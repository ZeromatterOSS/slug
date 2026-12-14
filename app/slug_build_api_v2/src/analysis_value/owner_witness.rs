//! Bounded canonical preimages for configured owner equality witnesses.

use dupe::Dupe;
use sha2::Digest;
use sha2::Sha256;
use slug_identity_v2::CanonicalLabel;
use starlark_map::Hashed;
use starlark_map::small_map::BoundedMapError;
use starlark_map::small_map::SmallMap;

use super::AnalysisValueData;
use crate::AnalysisArtifact;
use crate::AnalysisDepset;
use crate::AnalysisDepsetSuccessor;
use crate::AnalysisValue;
use crate::AnalysisValueType;
use crate::CallableParameterMode;
use crate::CallableSourceAuthority;
use crate::DefaultInfo;
use crate::FilesToRunProvider;
use crate::OwnerDependencyProviderWitnesses;
use crate::ProviderIdentity;
use crate::ProviderValue;
use crate::RetainedArgsInputs;
use crate::RetainedArgsMapper;
use crate::RetainedRunfiles;
use crate::RunfilesConflictPolicy;
use crate::published_value::FunctionEvaluationOwner;
use crate::published_value::FunctionOwnerDomain;
use crate::published_value::FunctionSymbolName;
use crate::published_value::PublishedNode;
use crate::published_value::PublishedParameterRequirement;
use crate::published_value::PublishedScalar;
use crate::published_value::PublishedValueRef;
use crate::published_value::closed_original_graph_witness;
use crate::providers::OwnerProviderWitness;

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum WitnessError {
    Limit,
    Unsupported,
    Invalid,
}

type Result<T = ()> = std::result::Result<T, WitnessError>;

/// The optional caller accounts for this debit even when a proof refuses.
pub struct WitnessBudget {
    work: usize,
    bytes: usize,
}

impl WitnessBudget {
    pub fn new(work: usize, bytes: usize) -> Self {
        Self { work, bytes }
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
}

impl<'a> WitnessWriter<'a> {
    pub fn new(budget: &'a mut WitnessBudget, domain: &[u8]) -> Result<Self> {
        let mut writer = Self {
            hash: Sha256::new(),
            budget,
        };
        writer.bytes(domain)?;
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
    write_dependency_values(writer, dependencies, native_values, None)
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
    writer.budget().charge(1, root_bytes)?;
    let mut roots = Vec::new();
    roots
        .try_reserve_exact(count)
        .map_err(|_| WitnessError::Limit)?;
    if roots.capacity() != count {
        return Err(WitnessError::Limit);
    }
    write_dependency_values(writer, dependencies, native_values, Some(&mut roots))?;
    if roots.len() != count {
        return Err(WitnessError::Invalid);
    }
    writer.child(|budget| closed_original_graph_witness(&roots, budget, descriptors, graph_bytes))
}

fn write_dependency_values<'a>(
    writer: &mut WitnessWriter<'_>,
    dependencies: impl ExactSizeIterator<Item = DependencyRow<'a>>,
    native_values: &AnalysisValue,
    mut roots: Option<&mut Vec<&'a PublishedValueRef>>,
) -> Result {
    let mut values = SourceValues {
        writer,
        aliases: SmallMap::new(),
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
            match providers.len() {
                0 => values.writer.tag(0)?,
                1 => {
                    values.writer.tag(1)?;
                    values
                        .default_info(providers.default_info().ok_or(WitnessError::Unsupported)?)?;
                }
                _ => return Err(WitnessError::Unsupported),
            }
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

struct SourceValues<'a, 'b> {
    writer: &'a mut WitnessWriter<'b>,
    aliases: SmallMap<Key, usize>,
}

impl SourceValues<'_, '_> {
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
                    groups = Some(info.groups());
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
            // OutputGroupInfo is constructed in UTF-16 key order.
            self.writer.count(groups.len())?;
            for (name, files) in groups.iter() {
                self.writer.text(name)?;
                self.depset(files)?;
            }
        }
        Ok(original)
    }

    fn ordinal(&mut self, key: Key) -> Result<bool> {
        self.writer.budget().charge(1, 0)?;
        let key = Hashed::new(key);
        let mut charge = |work, bytes| self.writer.budget().charge(work, bytes);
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

    fn source(&mut self, artifact: &AnalysisArtifact) -> Result {
        let AnalysisArtifact::Source(label) = artifact else {
            return Err(WitnessError::Unsupported);
        };
        self.writer.label(label)
    }

    fn optional_source(&mut self, artifact: Option<&AnalysisArtifact>) -> Result {
        self.writer.tag(u8::from(artifact.is_some()))?;
        if let Some(artifact) = artifact {
            self.source(artifact)?;
        }
        Ok(())
    }

    fn depset(&mut self, depset: &AnalysisDepset) -> Result {
        self.ordinal(Key::DepsetOccurrence(
            depset.occurrence().publication_pointer(),
        ))?;
        if !self.ordinal(Key::DepsetNode(depset.pointer()))? {
            return Ok(());
        }
        self.writer.text(depset.order().as_str())?;
        let mut successors = depset.successors();
        match (depset.element_type(), successors.len()) {
            (AnalysisValueType::Empty, 0) => self.writer.tag(0),
            (AnalysisValueType::Artifact, 1) => {
                let Some(AnalysisDepsetSuccessor::Direct(value)) = successors.next() else {
                    return Err(WitnessError::Unsupported);
                };
                let AnalysisValueData::Artifact(artifact, _) = value.0.as_ref() else {
                    return Err(WitnessError::Unsupported);
                };
                self.writer.tag(1)?;
                self.source(artifact)
            }
            _ => Err(WitnessError::Unsupported),
        }
    }

    fn runfiles(&mut self, runfiles: &RetainedRunfiles) -> Result {
        self.depset(&runfiles.files)?;
        if !runfiles.files.is_empty() || runfiles.empty_filenames.successors().len() != 0 {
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
        self.optional_source(info.executable())?;
        self.files_to_run(info.files_to_run())
    }

    fn files_to_run(&mut self, info: &FilesToRunProvider) -> Result {
        if info.support.is_some() {
            return Err(WitnessError::Unsupported);
        }
        self.depset(info.files())?;
        self.optional_source(info.executable())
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
                self.source(artifact)
            }
            AnalysisValueData::Depset(depset) => {
                self.writer.tag(5)?;
                self.depset(depset)
            }
            _ => Err(WitnessError::Unsupported),
        }
    }
}

#[cfg(test)]
mod tests;
