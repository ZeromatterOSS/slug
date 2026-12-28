//! Joint native and sealed File depset occurrences for authored Args.
use super::*;
use crate::AnalysisArtifact;
use crate::AnalysisDepset;
use crate::AnalysisDepsetNodeIdentity;
use crate::AnalysisDepsetOccurrence;
use crate::AnalysisDepsetSuccessor;
use crate::analysis_value::AnalysisProjectionIdentity;
use crate::AnalysisValueType;
use crate::ArtifactInputSource;
use crate::ArtifactInputs;
use crate::DefaultInfo;
use crate::FilesToRunProvider;
use crate::OutputGroupInfo;
use crate::RetainedArgCall;
use crate::RetainedArgsInputs;
use crate::RetainedVectorSource;
use crate::RetainedRunfiles;
use crate::RunfilesConflictPolicy;
use crate::RunfilesSymlinkDepset;
use crate::analysis_value::owner_witness::CompactFileConfigurations;
use crate::analysis_value::owner_witness::write_support_tree_artifact;
use crate::args_mapper::RetainedPublishedArgsDepset;
use crate::published_value::PublishedDepset;
use crate::published_value::PublishedDepsetInputs;

/// Borrowed File and callback roots in the surrounding owner frame's order.
/// Every kind has its own tag. An owner proof must supply all roots that can
/// share these aliases, including roots outside its selected command.
#[doc(hidden)]
pub enum AuthoredFileDepset<'a> {
    Evaluator(&'a RetainedVectorSource),
    Published(&'a RetainedPublishedArgsDepset),
    /// `rules_rust` direct aliases or transitive CrateInfo occurrences.
    PublishedRustCrates(&'a RetainedPublishedArgsDepset),
    /// An entire vector call, including mapper, ordered parameters, and input.
    MappedCall(&'a RetainedArgCall),
    DefaultInfo(&'a DefaultInfo),
    OutputGroups(&'a OutputGroupInfo),
    SpawnInputs(&'a ArtifactInputs),
    FilesToRun(&'a FilesToRunProvider),
    /// One producer-checked supported executable. Its tree and the ordinary
    /// files must remain in the same alias registry as all other owner roots.
    SupportedInvocation(&'a FilesToRunProvider),
}

pub(super) trait FileAuthority {
    fn verify(&mut self, file: &AnalysisArtifact, budget: &mut WitnessBudget) -> Result;

    fn reserve(&mut self, _budget: &mut WitnessBudget, _scratch: &mut usize) -> Result {
        Ok(())
    }

    fn sealed_domain(&self) -> &'static [u8] {
        b"slug-closed-original-sealed-file-depsets-v1"
    }

    fn permits_dictionary(&self) -> bool {
        false
    }

    fn permits_struct(&self) -> bool {
        false
    }

    fn write_file(&mut self, wire: &mut WitnessWriter<'_>, file: &AnalysisArtifact) -> Result {
        self.verify(file, wire.budget())?;
        write_file_artifact(wire, file, |wire, bytes, _| wire.bytes(bytes))
    }
}

impl<F: FnMut(&AnalysisArtifact, &mut WitnessBudget) -> Result> FileAuthority for F {
    fn verify(&mut self, file: &AnalysisArtifact, budget: &mut WitnessBudget) -> Result {
        self(file, budget)
    }
}

pub(super) struct CompactSealedFileAuthority<F> {
    verify: F,
    configurations: Option<CompactFileConfigurations>,
}

impl<F> CompactSealedFileAuthority<F> {
    pub(super) fn new(verify: F) -> Self {
        Self {
            verify,
            configurations: None,
        }
    }
}

impl<F: FnMut(&AnalysisArtifact, &mut WitnessBudget) -> Result> FileAuthority
    for CompactSealedFileAuthority<F>
{
    fn verify(&mut self, file: &AnalysisArtifact, budget: &mut WitnessBudget) -> Result {
        (self.verify)(file, budget)
    }

    fn reserve(&mut self, budget: &mut WitnessBudget, scratch: &mut usize) -> Result {
        self.configurations = Some(CompactFileConfigurations::reserve(
            size_of::<Self>(), budget, scratch,
        )?);
        Ok(())
    }

    fn sealed_domain(&self) -> &'static [u8] {
        b"slug-closed-original-sealed-file-depsets-v2"
    }

    fn permits_dictionary(&self) -> bool {
        true
    }

    fn permits_struct(&self) -> bool {
        true
    }

    fn write_file(&mut self, wire: &mut WitnessWriter<'_>, file: &AnalysisArtifact) -> Result {
        self.verify(file, wire.budget())?;
        let configurations = self.configurations.as_mut().ok_or(WitnessError::Invalid)?;
        write_file_artifact(wire, file, |wire, bytes, native| {
            configurations.write(wire, bytes, native)
        })
    }
}

pub(super) struct FileRoots<'a> {
    pub(super) operands: Option<&'a [AuthoredFileDepset<'a>]>,
    pub(super) aliases: usize,
    pub(super) verify: &'a mut dyn FileAuthority,
}

#[derive(Eq, PartialEq, Hash)]
enum Key {
    Occurrence(AnalysisDepsetOccurrence),
    NativeNode(AnalysisDepsetNodeIdentity),
    NativeTuple(AnalysisProjectionIdentity),
    // Runfiles roots retain the backing for each of these exact node keys.
    EmptyRunfilesSymlinks((usize, u32)),
}

type Index = ReversibleIndex<Key, 2, 4>;

pub(super) struct FileAliasIndex(Index);

#[cfg(test)]
impl FileAliasIndex {
    pub(super) fn is_empty(&self) -> bool {
        self.0.len() == 0
    }
}

pub(super) struct FileAliases<'a> {
    index: Index,
    verify: &'a mut dyn FileAuthority,
    pub(super) rust_crates: bool,
}

impl<'a> FileAliases<'a> {
    pub(super) fn new(
        count: usize,
        budget: &mut WitnessBudget,
        scratch: &mut usize,
        verify: &'a mut dyn FileAuthority,
    ) -> Result<Self> {
        Ok(Self::from_index(Self::reserve_index(count, budget, scratch)?, verify))
    }

    pub(super) fn reserve_index(
        count: usize,
        budget: &mut WitnessBudget,
        scratch: &mut usize,
    ) -> Result<FileAliasIndex> {
        let (initialization, bytes) = Index::quote(count).ok_or(WitnessError::Limit)?;
        let bytes = bytes
            .checked_add(size_of::<Self>() + size_of::<&[AuthoredFileDepset<'_>]>())
            .ok_or(WitnessError::Limit)?;
        let left = scratch.checked_sub(bytes).ok_or(WitnessError::Limit)?;
        budget.charge(initialization + 1, bytes)?;
        let index = Index::try_new(count).ok_or(WitnessError::Limit)?;
        *scratch = left;
        Ok(FileAliasIndex(index))
    }

    pub(super) fn from_index(index: FileAliasIndex, verify: &'a mut dyn FileAuthority) -> Self {
        Self { index: index.0, verify, rust_crates: false }
    }

    pub(super) fn retire(mut self) -> FileAliasIndex {
        // Each vacant insertion already paid for reverse removal.
        self.index.truncate(0);
        FileAliasIndex(self.index)
    }

    pub(super) fn write_file(
        &mut self,
        wire: &mut WitnessWriter<'_>,
        file: &AnalysisArtifact,
    ) -> Result {
        wire.budget().charge(1, 0)?;
        self.verify.write_file(wire, file)
    }

    pub(super) fn sealed_domain(&self) -> &'static [u8] {
        self.verify.sealed_domain()
    }

    pub(super) fn permits_dictionary(&self) -> bool {
        self.rust_crates || self.verify.permits_dictionary()
    }

    pub(super) fn permits_struct(&self) -> bool {
        self.verify.permits_struct()
    }

    fn node(&mut self, wire: &mut WitnessWriter<'_>, files: &AnalysisDepset) -> Result {
        self.ordinal(wire, Key::NativeNode(files.node_identity()))
    }

    fn files_to_run(&mut self, wire: &mut WitnessWriter<'_>, files: &FilesToRunProvider) -> Result {
        require(files.support.is_none())?;
        self.node(wire, files.files())?;
        self.optional_file(wire, files.executable())
    }

    fn supported_invocation<'r>(
        &mut self,
        wire: &mut WitnessWriter<'_>,
        files: &'r FilesToRunProvider,
    ) -> Result<&'r AnalysisArtifact> {
        let support = files.support.as_ref().ok_or(WitnessError::Unsupported)?;
        let executable = files.executable().ok_or(WitnessError::Unsupported)?;
        let public = support.manifest.as_ref().ok_or(WitnessError::Unsupported)?;
        let mapping = support.repo_mapping_manifest.as_ref().ok_or(WitnessError::Unsupported)?;
        let runfiles = &support.runfiles;
        require(runfiles.empty_filenames.successors().len() == 0)?;
        self.node(wire, files.files())?;
        self.write_file(wire, executable)?;
        self.node(wire, &runfiles.files)?;
        self.empty_symlinks(wire, &runfiles.symlinks)?;
        self.empty_symlinks(wire, &runfiles.root_symlinks)?;
        wire.text(runfiles.empty_filenames.order().as_str())?;
        wire.count(runfiles.empty_filenames.depth())?;
        wire.tag(match runfiles.conflict_policy {
            RunfilesConflictPolicy::Warn => 0,
            RunfilesConflictPolicy::Error => 1,
        })?;
        wire.text(&runfiles.repository_prefix)?;

        self.write_support_tree(wire, &support.tree)?;
        for file in [&support.input_manifest, public, mapping] {
            require(matches!(file, AnalysisArtifact::Derived { output, .. }
                if output.kind() == crate::ActionOutputKind::File))?;
            self.write_file(wire, file)?;
        }
        let fixed = support.launch_environment.declared_fixed();
        wire.count(fixed.len())?;
        for (key, value) in fixed {
            wire.text(key)?;
            wire.text(value)?;
        }
        let inherited = support.launch_environment.inherited().iter();
        wire.count(inherited.len())?;
        for name in inherited {
            wire.text(name)?;
        }
        Ok(&support.tree)
    }

    fn write_support_tree(&mut self, wire: &mut WitnessWriter<'_>, tree: &AnalysisArtifact) -> Result {
        wire.budget().charge(1, 0)?;
        self.verify.verify(tree, wire.budget())?;
        write_support_tree_artifact(wire, tree)
    }

    fn empty_symlinks(&mut self, wire: &mut WitnessWriter<'_>, links: &RunfilesSymlinkDepset) -> Result {
        wire.budget().charge(1, 0)?;
        require(links.successors().len() == 0)?;
        self.ordinal(wire, Key::EmptyRunfilesSymlinks(links.node_key()))?;
        wire.text(links.order().as_str())?;
        wire.count(links.depth())
    }

    fn default_info(&mut self, wire: &mut WitnessWriter<'_>, info: &DefaultInfo) -> Result {
        self.node(wire, info.files())?;
        for runfiles in [info.default_runfiles(), info.data_runfiles()] {
            // Other runfiles classes must join the owner's symlink alias
            // partition as well. Keep this root restricted to canonical empty.
            wire.budget().charge(1, 0)?;
            require(runfiles.shares_canonical_empty())?;
            self.node(wire, &runfiles.files)?;
        }
        self.optional_file(wire, info.executable())?;
        self.files_to_run(wire, info.files_to_run())
    }

    fn optional_file(&mut self, wire: &mut WitnessWriter<'_>, file: Option<&AnalysisArtifact>) -> Result {
        wire.tag(u8::from(file.is_some()))?;
        if let Some(file) = file {
            self.write_file(wire, file)?;
        }
        Ok(())
    }

    fn ordinal(&mut self, wire: &mut WitnessWriter<'_>, key: Key) -> Result {
        let budget = wire.budget();
        budget.charge(1, 0)?;
        let ordinal = match self.index.entry(Hashed::new(key), || budget.charge(1, 0))? {
            Entry::Found(position) => position,
            Entry::Vacant(entry) => entry
                .insert(|| budget.charge(2, 0))?
                .ok_or(WitnessError::Limit)?,
        };
        wire.count(ordinal)
    }
}

fn optional_text(wire: &mut WitnessWriter<'_>, text: Option<&str>) -> Result {
    wire.tag(u8::from(text.is_some()))?;
    if let Some(text) = text {
        wire.text(text)?;
    }
    Ok(())
}

fn file_set_type(ty: AnalysisValueType, successors: usize, rust_crates: bool) -> Result<u8> {
    match (ty, successors) {
        (AnalysisValueType::Empty, 0) => Ok(0),
        (AnalysisValueType::Artifact, 1..) => Ok(1),
        (AnalysisValueType::Struct, 1..) if rust_crates => Ok(2),
        _ => Err(WitnessError::Unsupported),
    }
}

fn sealed_inputs<'a>(
    original: &'a PublishedValueRef,
    rust_crates: bool,
) -> Result<(&'a PublishedDepset, PublishedDepsetInputs<'a>, u8)> {
    let PublishedNode::Depset(row) = original.node() else {
        return Err(WitnessError::Unsupported);
    };
    let inputs = original
        .arena()
        .depset_inputs(row)
        .map_err(original_error)?;
    let element = file_set_type(row.element_type, inputs.len(), rust_crates)?;
    Ok((row, inputs, element))
}

fn file_child(original: &PublishedValueRef) -> Result {
    if matches!(body(original)?, Body::File(_)) {
        Ok(())
    } else {
        Err(WitnessError::Unsupported)
    }
}

/// Admit the exact provider classes used by the pinned rules_rust crate
/// depsets. Their body, with every named field and original alias, is emitted
/// through the existing provider definition writer.
fn checked_rust_crate_provider<'a>(
    original: &'a PublishedValueRef,
    budget: &mut WitnessBudget,
) -> Result<&'a ProviderIdentity> {
    budget.charge(1, 0)?;
    let PublishedNode::Provider(row) = original.node() else {
        return Err(WitnessError::Unsupported);
    };
    if original.original_slot().is_none() || !row.has_schema
        || row.names.len() > 25 || row.files_to_run.is_some()
    {
        return Err(WitnessError::Unsupported);
    }
    let identity = row.identity.as_ref();
    let id = identity.user_id().ok_or(WitnessError::Unsupported)?;
    let bytes = id.source_label().len().checked_add(id.exported_name().len()).ok_or(WitnessError::Limit)?;
    budget.charge(2, bytes)?;
    match (id.source_label(), id.exported_name()) {
        ("@@rules_rust+//rust/private:providers.bzl", "CrateInfo") => Ok(identity),
        ("@@rules_rust+//rust/private:rustc.bzl", "AliasableDepInfo") => {
            budget.charge(row.names.len(), 0)?;
            require(row.names.iter().map(|name| name.as_str()).eq(["dep", "name"]))?;
            Ok(identity)
        }
        _ => Err(WitnessError::Unsupported),
    }
}

impl<D: DescriptorIndex> Registry<D> {
    pub(super) fn write_file_depset_roots(
        &mut self,
        wire: &mut WitnessWriter<'_>,
        roots: &[AuthoredFileDepset<'_>],
        aliases: &mut FileAliases<'_>,
        walk: &mut Walk<'_, '_, '_>,
    ) -> Result {
        wire.count(roots.len())?;
        let mut supported_tree = None;
        let mut has_canonical_default = false;
        for root in roots {
            wire.budget().charge(1, 0)?;
            match root {
                AuthoredFileDepset::Evaluator(source) => {
                    wire.tag(0)?;
                    aliases.node(wire, source.authored_file_depset().ok_or(WitnessError::Unsupported)?)?;
                }
                AuthoredFileDepset::Published(operand) | AuthoredFileDepset::PublishedRustCrates(operand) => {
                    let rust_crates = matches!(root, AuthoredFileDepset::PublishedRustCrates(_));
                    self.write_published_operand(
                        wire, operand, rust_crates, if rust_crates { 2 } else { 1 }, aliases, walk,
                    )?;
                }
                AuthoredFileDepset::MappedCall(call) => {
                    wire.tag(3)?;
                    self.write_mapped_call(wire, call, aliases, walk)?;
                }
                AuthoredFileDepset::DefaultInfo(info) => {
                    wire.tag(4)?;
                    aliases.default_info(wire, info)?;
                    has_canonical_default = true;
                }
                AuthoredFileDepset::OutputGroups(groups) => {
                    wire.tag(5)?;
                    wire.count(groups.groups().len())?;
                    // Names are already sorted in the canonical UTF-16 order.
                    for (name, files) in groups.groups().iter() {
                        wire.text(name)?;
                        aliases.node(wire, files)?;
                    }
                }
                AuthoredFileDepset::FilesToRun(files) => {
                    wire.tag(7)?;
                    aliases.files_to_run(wire, files)?;
                }
                AuthoredFileDepset::SupportedInvocation(files) => {
                    require(supported_tree.is_none())?;
                    wire.tag(10)?;
                    supported_tree = Some(aliases.supported_invocation(wire, files)?);
                }
                AuthoredFileDepset::SpawnInputs(inputs) => {
                    wire.tag(6)?;
                    wire.count(inputs.sources().len())?;
                    for input in inputs.sources() {
                        match input {
                            ArtifactInputSource::Direct(file) => {
                                wire.tag(0)?;
                                aliases.write_file(wire, file)?;
                            }
                            ArtifactInputSource::Depset(files) => {
                                wire.tag(1)?;
                                aliases.node(wire, files.retained_depset())?;
                            }
                            ArtifactInputSource::FilesToRun(files) => {
                                wire.tag(2)?;
                                aliases.files_to_run(wire, files)?;
                            }
                        }
                    }
                }
            }
        }

        if supported_tree.is_some() {
            // All admitted DefaultInfo runfiles are physically canonical.
            // These two anchors recover sharing with the invocation without
            // perturbing the wire for owners without supported invocations.
            wire.tag(u8::from(has_canonical_default))?;
            if has_canonical_default {
                let empty = RetainedRunfiles::canonical_empty();
                aliases.empty_symlinks(wire, &empty.symlinks)?;
                aliases.empty_symlinks(wire, &empty.root_symlinks)?;
            }
        }

        // Insertion order doubles as the bounded work list. Nodes own their
        // backing and typed occurrence keys own their token until completion.
        let mut next = 0;
        while next < aliases.index.len() {
            wire.budget().charge(1, 0)?;
            if let Some(Key::NativeNode(node)) = aliases.index.key(next) {
                let native = node.depset().clone();
                wire.tag(0)?;
                wire.count(next)?;
                self.write_native_file_depset(wire, &native, aliases, walk, supported_tree)?;
            }
            next += 1;
        }
        wire.tag(1)
    }

    fn write_published_operand(
        &mut self,
        wire: &mut WitnessWriter<'_>,
        operand: &RetainedPublishedArgsDepset,
        rust_crates: bool,
        tag: u8,
        aliases: &mut FileAliases<'_>,
        walk: &mut Walk<'_, '_, '_>,
    ) -> Result {
        let original = operand.original();
        let native = operand.depset();
        let (row, _, element) = sealed_inputs(original, rust_crates)?;
        require(element == 0 || (element == 2) == rust_crates)?;
        aliases.rust_crates |= rust_crates;
        // Lowering already validated the private operand pair. Preserve its
        // original rewrap row and verify the same producer occurrence here.
        require(original.original_slot().is_some()
            && native.occurrence().shares_with(&row.occurrence)
            && native.order() == row.order
            && native.element_type() == row.element_type
            && native.depth() == row.depth)?;
        let raw = self.ordinal(
            wire.budget(), original, walk.locate_roots, walk.phase, walk.mixed.as_mut(),
        )?;
        wire.tag(tag)?;
        wire.count(raw as usize)?;
        aliases.node(wire, native)
    }

    fn write_mapped_call(
        &mut self,
        wire: &mut WitnessWriter<'_>,
        call: &RetainedArgCall,
        aliases: &mut FileAliases<'_>,
        walk: &mut Walk<'_, '_, '_>,
    ) -> Result {
        let vector = match call {
            RetainedArgCall::AddAll(vector) => {
                wire.tag(0)?;
                vector
            }
            RetainedArgCall::AddJoined(vector) => {
                wire.tag(1)?;
                vector
            }
            RetainedArgCall::Scalar(_) => return Err(WitnessError::Unsupported),
        };
        let RetainedVectorSource::Mapped { inputs, mapper, registration_location } = vector.source()
        else {
            return Err(WitnessError::Unsupported);
        };
        let options = vector.options();
        for text in [&options.arg_name, &options.format_each, &options.before_each,
            &options.join_with, &options.format_joined, &options.terminate_with,
            registration_location] {
            optional_text(wire, text.as_deref())?;
        }
        wire.tag(u8::from(options.omit_if_empty)
            | (u8::from(options.uniquify) << 1)
            | (u8::from(options.expand_directories) << 2))?;
        match inputs {
            RetainedArgsInputs::PublishedDepset(operand) => {
                let rust_crates = operand.depset().element_type() == AnalysisValueType::Struct;
                self.write_published_operand(wire, operand, rust_crates, 0, aliases, walk)?;
            }
            RetainedArgsInputs::Depset(native) => {
                wire.tag(1)?;
                // In this branch a Struct depset has no retained raw root to
                // authenticate the pinned provider operand classes.
                file_set_type(native.element_type(), native.successors().len(), false)?;
                aliases.node(wire, native)?;
            }
            RetainedArgsInputs::Sequence(values) => {
                wire.tag(2)?;
                wire.count(values.len())?;
                for value in values.iter() {
                    self.write_mapped_value(wire, value, aliases, walk, true)?;
                }
            }
        }
        let callable = mapper.published_callable();
        require(callable.original_slot().is_some()
            && matches!(callable.node(), PublishedNode::Function(_)))?;
        let raw = self.ordinal(
            wire.budget(), callable, walk.locate_roots, walk.phase, walk.mixed.as_mut(),
        )?;
        wire.count(raw as usize)
    }

    fn write_mapped_value(
        &mut self,
        wire: &mut WitnessWriter<'_>,
        value: &AnalysisValue,
        aliases: &mut FileAliases<'_>,
        walk: &mut Walk<'_, '_, '_>,
        tuple: bool,
    ) -> Result {
        if let Some(original) = value.original_origin() {
            // Use the same raw occurrence as providers, callable captures and
            // all other operands. Native and original values are distinct.
            wire.tag(0)?;
            let raw = self.ordinal(
                wire.budget(), original, walk.locate_roots, walk.phase, walk.mixed.as_mut(),
            )?;
            return wire.count(raw as usize);
        }
        match value.kind() {
            AnalysisValueKind::Artifact(file) => {
                wire.tag(1)?;
                aliases.write_file(wire, file)
            }
            AnalysisValueKind::String(value) => {
                wire.tag(2)?;
                wire.text(value)
            }
            AnalysisValueKind::Tuple([file, path]) if tuple
                && matches!(file.kind(), AnalysisValueKind::Artifact(_))
                && matches!(path.kind(), AnalysisValueKind::String(_)) =>
            {
                wire.tag(3)?;
                let exact = value.container_identity().ok_or(WitnessError::Invalid)?;
                aliases.ordinal(wire, Key::NativeTuple(exact))?;
                self.write_mapped_value(wire, file, aliases, walk, false)?;
                self.write_mapped_value(wire, path, aliases, walk, false)
            }
            _ => Err(WitnessError::Unsupported),
        }
    }

    fn write_native_file_depset(
        &mut self,
        wire: &mut WitnessWriter<'_>,
        native: &AnalysisDepset,
        aliases: &mut FileAliases<'_>,
        walk: &mut Walk<'_, '_, '_>,
        supported_tree: Option<&AnalysisArtifact>,
    ) -> Result {
        let successors = native.successors();
        aliases.ordinal(wire, Key::Occurrence(native.occurrence()))?;
        let element = file_set_type(native.element_type(), successors.len(), aliases.rust_crates)?;
        wire.tag(element)?;
        wire.text(native.order().as_str())?;
        // Native publication equality derives shape from the ordered slots.
        wire.count(successors.len())?;
        for successor in successors {
            match successor {
                AnalysisDepsetSuccessor::Direct(value) if element == 2 => {
                    let original = value.original_origin().ok_or(WitnessError::Unsupported)?;
                    let identity = checked_rust_crate_provider(original, wire.budget())?;
                    require(matches!(value.kind(), AnalysisValueKind::Provider(provider)
                        if provider.identity() == identity))?;
                    wire.tag(3)?;
                    let raw = self.ordinal(wire.budget(), original, walk.locate_roots,
                        walk.phase, walk.mixed.as_mut())?;
                    wire.count(raw as usize)?;
                }
                AnalysisDepsetSuccessor::Direct(value) => {
                    let AnalysisValueKind::Artifact(artifact) = value.kind() else {
                        return Err(WitnessError::Unsupported);
                    };
                    if let Some(original) = value.original_origin() {
                        wire.tag(1)?;
                        file_child(original)?;
                        let raw = self.ordinal(
                            wire.budget(),
                            original,
                            walk.locate_roots,
                            walk.phase,
                            walk.mixed.as_mut(),
                        )?;
                        wire.count(raw as usize)?;
                    } else {
                        wire.tag(0)?;
                        if matches!(artifact, AnalysisArtifact::Derived { output, .. }
                            if output.kind() == crate::ActionOutputKind::RunfilesTree)
                        {
                            wire.budget().charge(1, 0)?;
                            require(supported_tree.is_some_and(|tree| {
                                match (tree, artifact) {
                                    (AnalysisArtifact::Derived { owner: left, output: a },
                                        AnalysisArtifact::Derived { owner: right, output: b }) =>
                                            a.shares_backing_with(b)
                                                && std::ptr::eq(left.label(), right.label())
                                                && std::sync::Arc::ptr_eq(
                                                    left.configuration_backing(),
                                                    right.configuration_backing(),
                                                )
                                                && left.toolchain_execution_platform()
                                                    .map(std::sync::Arc::as_ptr)
                                                    == right.toolchain_execution_platform()
                                                        .map(std::sync::Arc::as_ptr),
                                    _ => false,
                                }
                            }))?;
                            aliases.write_support_tree(wire, artifact)?;
                        } else {
                            aliases.write_file(wire, artifact)?;
                        }
                    }
                }
                AnalysisDepsetSuccessor::Transitive(child) => {
                    wire.tag(2)?;
                    aliases.ordinal(wire, Key::NativeNode(child.node_identity()))?;
                }
            }
        }
        Ok(())
    }

    pub(super) fn write_sealed_file_depset(
        &mut self,
        wire: &mut WitnessWriter<'_>,
        original: &PublishedValueRef,
        aliases: &mut FileAliases<'_>,
        walk: &mut Walk<'_, '_, '_>,
    ) -> Result {
        let (row, inputs, element) = sealed_inputs(original, aliases.rust_crates)?;
        wire.tag(6)?;
        aliases.ordinal(wire, Key::Occurrence(row.occurrence.clone()))?;
        wire.tag(element)?;
        wire.text(row.order.as_str())?;
        wire.count(row.depth)?;
        wire.count(inputs.len())?;
        for input in inputs.iter() {
            wire.tag(u8::from(input.is_transitive()))?;
            let child = original
                .arena()
                .resolve(input.edge())
                .map_err(original_error)?;
            if input.is_transitive() {
                let (_, _, child_element) = sealed_inputs(&child, aliases.rust_crates)?;
                require(child_element == 0 || child_element == element)?;
            } else if element == 2 {
                checked_rust_crate_provider(&child, wire.budget())?;
            } else {
                file_child(&child)?;
            }
            let raw = self.ordinal(
                wire.budget(),
                &child,
                walk.locate_roots,
                walk.phase,
                walk.mixed.as_mut(),
            )?;
            wire.count(raw as usize)?;
        }
        Ok(())
    }

    pub(super) fn compare_sealed_file_depsets(
        &mut self,
        budget: &mut WitnessBudget,
        first: &PublishedValueRef,
        alternate: &PublishedValueRef,
        walk: &mut Walk<'_, '_, '_>,
        definitions: usize,
        rust_crates: bool,
    ) -> Result {
        budget.charge(1, 0)?;
        let (left, left_inputs, left_element) = sealed_inputs(first, rust_crates)?;
        let (right, right_inputs, right_element) = sealed_inputs(alternate, rust_crates)?;
        require(
            left.occurrence.shares_with(&right.occurrence)
                && left.order == right.order
                && left.depth == right.depth
                && left_element == right_element
                && left_inputs.len() == right_inputs.len(),
        )?;
        for (left, right) in left_inputs.iter().zip(right_inputs.iter()) {
            budget.charge(1, 0)?;
            require(left.is_transitive() == right.is_transitive())?;
            let left = first.arena().resolve(left.edge()).map_err(original_error)?;
            let right = alternate
                .arena()
                .resolve(right.edge())
                .map_err(original_error)?;
            let expected = self.ordinal(
                budget,
                &left,
                walk.locate_roots,
                walk.phase,
                walk.mixed.as_mut(),
            )?;
            let actual = self.ordinal(
                budget,
                &right,
                walk.locate_roots,
                walk.phase,
                walk.mixed.as_mut(),
            )?;
            require(expected == actual && self.primary.len() == definitions)?;
        }
        Ok(())
    }
}

#[test]
fn supported_invocation_preserves_runfiles_aliases_and_exact_tree_authority() {
    use std::sync::Arc;

    use crate::{ActionOutput, ActionOutputKind, AnalysisConfiguredTargetKey, DerivedArtifactRoot};
    use slug_configuration_v2::SlugConfiguration;
    use slug_configuration_v2::native::host::{AutoCpuToken, HostConversionInputs, HostPathFlavor};
    use slug_identity_v2::CanonicalLabel;

    let host = HostConversionInputs::new(
        Some(AutoCpuToken::K8), Some(HostPathFlavor::Unix), None, Arc::from([]), Arc::from([]),
    ).unwrap();
    let configuration = SlugConfiguration::default_target(&host).unwrap();
    let root = DerivedArtifactRoot::bin(configuration.clone()).unwrap();
    let owner = AnalysisConfiguredTargetKey::new(
        CanonicalLabel::parse("@@//:process_wrapper").unwrap(), configuration.shared_canonical_bytes(),
    );
    let artifact = |path, kind| AnalysisArtifact::Derived {
        owner: owner.clone(),
        output: ActionOutput::new(root.clone(), path, kind),
    };
    let executable = artifact("wrapper", ActionOutputKind::File);
    let tree = artifact("wrapper.runfiles", ActionOutputKind::RunfilesTree);
    let support = Arc::new(crate::RunfilesSupport {
        runfiles: RetainedRunfiles::empty().with_artifact(executable.clone()).unwrap(),
        tree: tree.clone(),
        input_manifest: artifact("wrapper.runfiles_manifest", ActionOutputKind::File),
        manifest: Some(artifact("wrapper.runfiles/MANIFEST", ActionOutputKind::File)),
        repo_mapping_manifest: Some(artifact("wrapper.repo_mapping", ActionOutputKind::File)),
        launch_environment: Default::default(),
    });
    let provider = DefaultInfo::from_executable(executable, None).unwrap()
        .with_runfiles_support(support).unwrap().into_files_to_run();
    let empty = DefaultInfo::empty();
    let prove = |files: &FilesToRunProvider, admit_tree: bool, budget: &mut WitnessBudget| {
        crate::published_value::closed_original_graph_with_file_depsets(
            &[],
            &[AuthoredFileDepset::DefaultInfo(&empty), AuthoredFileDepset::SupportedInvocation(files)],
            |value, budget| {
                budget.charge(1, 0)?;
                if value == &tree && !admit_tree {
                    return Err(WitnessError::Unsupported);
                }
                Ok(())
            },
            budget, 32, 64, 64 << 10,
            |_, _| Err(WitnessError::Unsupported),
            |_, _| Err(WitnessError::Unsupported),
        )
    };
    let full = || WitnessBudget::new(8192, 1 << 20);
    let mut measured = full();
    let shared = prove(&provider, true, &mut measured).unwrap();
    let used = (8192 - measured.remaining().0, (1 << 20) - measured.remaining().1);
    assert_eq!(prove(&provider, true, &mut WitnessBudget::new(used.0, used.1)), Ok(shared));
    assert_eq!(
        prove(&provider, true, &mut WitnessBudget::new(used.0 - 1, used.1)),
        Err(WitnessError::Limit),
    );
    assert_eq!(prove(&provider, false, &mut full()), Err(WitnessError::Unsupported));
    let mut split = provider;
    Arc::make_mut(split.support.as_mut().unwrap()).runfiles.symlinks = RunfilesSymlinkDepset::empty();
    assert_ne!(prove(&split, true, &mut full()).unwrap(), shared);
}
