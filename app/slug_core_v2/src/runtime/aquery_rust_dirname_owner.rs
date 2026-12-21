//! Closed rules_rust File mapper operands from the original Rustc Args.

use std::sync::LazyLock;

use slug_analysis_v2::ConfigurationKind;
use slug_analysis_v2::ConfiguredSpawnActionView;
use slug_analysis_v2::ConfiguredTargetKey;
use slug_analysis_v2::ConfiguredToolchainContextRow;
use slug_build_api_v2::ActionOutput;
use slug_build_api_v2::ActionOutputKind;
use slug_build_api_v2::AnalysisArtifact;
use slug_build_api_v2::AnalysisConfiguredTargetKey;
use slug_build_api_v2::AnalysisDepset;
use slug_build_api_v2::AnalysisValueKind;
use slug_build_api_v2::AnalysisValueType;
use slug_build_api_v2::ArtifactInputs;
use slug_build_api_v2::RetainedArgCall;
use slug_build_api_v2::RetainedArgsInputs;
use slug_build_api_v2::RetainedCommandLineSegment;
use slug_build_api_v2::RetainedVectorOptions;
use slug_build_api_v2::RetainedVectorSource;
use slug_build_api_v2::SpawnSpec;
#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
use slug_build_api_v2::actions::ObservedSpawnArguments;
use slug_build_api_v2::published_value::PublishedNode;
use slug_build_api_v2::published_value::PublishedValueIdentity;
use slug_build_api_v2::published_value::PublishedValueRef;
use slug_identity_v2::CanonicalLabel;
use slug_query_v2::receipt::GraphReceiptError;
use slug_query_v2::receipt::GraphReceiptLimit;
use slug_query_v2::receipt::GraphReceiptRecord;
use slug_query_v2::receipt::GraphReceiptValue;
use slug_query_v2::receipt::WrittenGraphValue;
use starlark_map::small_map::SmallMap;

use super::super::configured_receipt::write_label;
use super::super::file_depset_graph::NativeFileSlot;
use super::super::file_depset_graph::native_file_slot;
use super::plain_file_owner::FileOwnerFrame;
use super::rustc_mapper::MAX_MAPPER_SOURCE_ROWS;
use super::rustc_mapper::PinnedFileMapper;
use super::rustc_mapper::pinned_file_mapper;

pub(super) const SUPPLEMENT: u16 = 3;
pub(in crate::runtime) const MAX_SLOTS: usize = 128;
const MAX_DESCRIPTORS: usize = 2 * (MAX_SLOTS + 1) + 1;
type FileDescriptors = SmallMap<PublishedValueIdentity, ()>;
const MAX_RECIPE_VISITS: usize = 4096;
const SHAPE: GraphReceiptError = GraphReceiptError::Unsupported("Rust stdlib dirname shape");
const BINDING: GraphReceiptError = GraphReceiptError::Unsupported("Rust stdlib dirname binding");
static TOOLCHAIN: LazyLock<CanonicalLabel> =
    LazyLock::new(|| CanonicalLabel::parse("@@rules_rust+//rust:toolchain_type").unwrap());

pub(in crate::runtime) fn selected_bootstrap_rustc(
    owner: &ConfiguredTargetKey,
    spawn: &SpawnSpec,
) -> bool {
    let label = owner.label();
    spawn.mnemonic() == "Rustc"
        && owner.configuration().kind() == ConfigurationKind::Target
        && label.package().repo().is_root()
        && label.package().package().as_str() == "app/slug_cli_v2"
        && label.target().as_str() == "slug"
        && spawn.outputs().first().is_some_and(|primary| {
            primary.kind() == ActionOutputKind::File
                && primary.root_relative_path() == "app/slug_cli_v2/slug"
        })
}

pub(super) struct RustFileMapperOwner<'a> {
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    spawn: &'a SpawnSpec,
    files: FileOwnerFrame,
    route: PinnedStdlibInputRoute,
    toolchain: &'a ConfiguredToolchainContextRow,
    toolchain_row: u32,
    native_roots: [u8; 3],
    mapped: &'a AnalysisDepset,
    args_original: &'a PublishedValueRef,
    provider_original: Option<&'a PublishedValueRef>,
    out_dir: Option<OutDirOperand<'a>>,
}

struct OutDirOperand<'a> {
    position: [u32; 2],
    artifact: &'a AnalysisArtifact,
    original: &'a PublishedValueRef,
    mapper: &'a PublishedValueRef,
}

fn out_dir_options(options: &RetainedVectorOptions) -> bool {
    options.arg_name.is_none()
        && options.format_each.as_deref() == Some("--out-dir=%s")
        && options.before_each.is_none()
        && options.join_with.is_none()
        && options.format_joined.is_none()
        && options.omit_if_empty
        && !options.uniquify
        && !options.expand_directories
        && options.terminate_with.is_none()
}

fn is_primary_file(
    artifact: &AnalysisArtifact,
    expected_owner: &AnalysisConfiguredTargetKey,
    primary: &ActionOutput,
) -> bool {
    matches!(artifact, AnalysisArtifact::Derived { owner, output }
        if owner == expected_owner && output == primary && output.kind() == ActionOutputKind::File)
}

fn out_dir_operand<'a>(
    inputs: &'a RetainedArgsInputs,
    expected_owner: &AnalysisConfiguredTargetKey,
    primary: &ActionOutput,
    position: [u32; 2],
    mapper: &'a PublishedValueRef,
) -> Option<OutDirOperand<'a>> {
    let RetainedArgsInputs::Sequence(operands) = inputs else {
        return None;
    };
    let [operand] = operands.as_ref() else {
        return None;
    };
    let AnalysisValueKind::Artifact(artifact) = operand.kind() else {
        return None;
    };
    if !is_primary_file(artifact, expected_owner, primary) {
        return None;
    }
    let original = operand.original_origin()?;
    let PublishedNode::Native(atom) = original.node() else {
        return None;
    };
    if original.original_slot().is_none()
        || !matches!(atom.value().kind(), AnalysisValueKind::Artifact(exact) if exact == artifact)
    {
        return None;
    }
    Some(OutDirOperand {
        position,
        artifact,
        original,
        mapper,
    })
}

fn charge(remaining: &mut usize, amount: usize) -> Result<(), GraphReceiptError> {
    *remaining = remaining
        .checked_sub(amount)
        .ok_or(GraphReceiptError::Limit(GraphReceiptLimit::Visits))?;
    Ok(())
}

pub(in crate::runtime) fn selected_rust_toolchain<'a>(
    toolchains: &'a [ConfiguredToolchainContextRow],
    remaining: &mut usize,
) -> Result<(usize, &'a ConfiguredToolchainContextRow), GraphReceiptError> {
    charge(remaining, toolchains.len())?;
    let mut requested = toolchains.iter().enumerate().filter(|(_, row)| {
        let label = row.requested().label();
        label.package() == TOOLCHAIN.package() && label.target() == TOOLCHAIN.target()
    });
    let (toolchain_row, toolchain) = requested.next().ok_or(BINDING)?;
    if requested.next().is_some() {
        return Err(BINDING);
    }
    Ok((toolchain_row, toolchain))
}

/// The selected rust_std field and the ordinary input source belong to the
/// same admitted action. The caller independently authenticates the exact Args
/// call and retains all participating roots in its publication registry.
pub(super) struct PinnedStdlibRole<'a> {
    toolchain: &'a ConfiguredToolchainContextRow,
    toolchain_row: u32,
    provider_files: &'a AnalysisDepset,
    provider_original: Option<&'a PublishedValueRef>,
    inputs: &'a ArtifactInputs,
}

pub(super) struct PinnedStdlibBinding {
    pub(super) route: PinnedStdlibInputRoute,
    pub(super) native_roots: [u8; 3],
}

impl<'a> PinnedStdlibRole<'a> {
    pub(super) fn for_spawn(
        spawn: &ConfiguredSpawnActionView<'a>,
        remaining: &mut usize,
    ) -> Result<Self, GraphReceiptError> {
        Self::select(
            spawn.context().toolchain().ok_or(BINDING)?.rows(),
            spawn.spec().inputs(),
            remaining,
        )
    }

    fn select(
        toolchains: &'a [ConfiguredToolchainContextRow],
        inputs: &'a ArtifactInputs,
        remaining: &mut usize,
    ) -> Result<Self, GraphReceiptError> {
        let (toolchain_row, toolchain) = selected_rust_toolchain(toolchains, remaining)?;
        let selected = toolchain.selected().ok_or(BINDING)?;
        let provider = selected.info();
        if !provider.identity().is_builtin("ToolchainInfo") {
            return Err(BINDING);
        }
        let std = provider.field("rust_std").ok_or(BINDING)?;
        let AnalysisValueKind::Depset(provider_files) = std.kind() else {
            return Err(BINDING);
        };
        Ok(Self {
            toolchain,
            toolchain_row: toolchain_row as u32,
            provider_files,
            provider_original: std.original_origin(),
            inputs,
        })
    }

    pub(super) fn toolchain(&self) -> (u32, &'a ConfiguredToolchainContextRow) {
        (self.toolchain_row, self.toolchain)
    }

    pub(super) fn provider(&self) -> (&'a AnalysisDepset, Option<&'a PublishedValueRef>) {
        (self.provider_files, self.provider_original)
    }

    pub(super) fn bind(
        &self,
        mapped: &AnalysisDepset,
        remaining: &mut usize,
    ) -> Result<PinnedStdlibBinding, GraphReceiptError> {
        charge(remaining, MAX_SLOTS * 3)?;
        if !exact_stdlib_binding(mapped, self.provider_files) {
            return Err(BINDING);
        }
        let (route, declared) = pinned_stdlib_declared_input(self.inputs, mapped, remaining)
            .map_err(GraphReceiptError::Unsupported)?;
        if !exact_stdlib_binding(mapped, &declared) {
            return Err(BINDING);
        }

        // One guarded occurrence has three roles. The raw native node keys may
        // differ, and neither equals a sealed descriptor key.
        let args_key = mapped.node_identity();
        let input_key = declared.node_identity();
        let provider_key = self.provider_files.node_identity();
        let input_id = u8::from(input_key != args_key);
        let provider_id = if provider_key == args_key {
            0
        } else if provider_key == input_key {
            input_id
        } else {
            input_id + 1
        };
        Ok(PinnedStdlibBinding {
            route,
            native_roots: [0, input_id, provider_id],
        })
    }
}

pub(super) fn admit<'a>(
    spawn: &ConfiguredSpawnActionView<'a>,
    owner: &AnalysisConfiguredTargetKey,
    remaining: &mut usize,
) -> Result<RustFileMapperOwner<'a>, GraphReceiptError> {
    let role = PinnedStdlibRole::for_spawn(spawn, remaining)?;
    let (provider_files, provider_original) = role.provider();
    let mut call_budget = MAX_RECIPE_VISITS;
    let mut bound = None;
    let mut out_dir = None;
    let mut ambiguous_out_dir = false;
    let primary = spawn.spec().outputs().first().ok_or(BINDING)?;
    for (segment, args) in spawn.spec().command_line().segments().iter().enumerate() {
        charge(&mut call_budget, 1)?;
        charge(remaining, 1)?;
        let RetainedCommandLineSegment::ArgsSnapshot(args) = args else {
            continue;
        };
        for (call, operation) in args.recipe().calls().iter().enumerate() {
            charge(&mut call_budget, 1)?;
            charge(remaining, 1)?;
            let RetainedArgCall::AddAll(vector) = operation else {
                continue;
            };
            let RetainedVectorSource::Mapped { inputs, mapper, .. } = vector.source() else {
                continue;
            };
            let options = vector.options();
            if !ambiguous_out_dir
                && out_dir_options(options)
                && let Some(operand) = out_dir_operand(
                    inputs,
                    owner,
                    primary,
                    [segment as u32, call as u32],
                    mapper.published_callable(),
                )
            {
                ambiguous_out_dir = out_dir.replace(operand).is_some();
            }
            let RetainedArgsInputs::PublishedDepset(input) = inputs else {
                continue;
            };
            if options.before_each.as_deref() != Some("-L")
                || !options.uniquify
                || !options.omit_if_empty
                || !options.expand_directories
                || options.arg_name.is_some()
                || options.format_each.is_some()
                || options.join_with.is_some()
                || options.format_joined.is_some()
                || options.terminate_with.is_some()
                || !input.depset().shares_occurrence_with(provider_files)
            {
                continue;
            }
            // The only potentially deep callable check here is bounded to 256
            // source authority rows. Never execute a callback in the receipt.
            charge(remaining, MAX_MAPPER_SOURCE_ROWS)?;
            if pinned_file_mapper(mapper.published_callable()) != Some(PinnedFileMapper::Dirname) {
                continue;
            }
            if bound
                .replace((segment as u32, call as u32, input))
                .is_some()
            {
                return Err(SHAPE);
            }
        }
    }
    let (segment, call, input) = bound.ok_or(SHAPE)?;
    let mapped = input.depset();
    let PinnedStdlibBinding { route, native_roots } = role.bind(mapped, remaining)?;
    let (toolchain_row, toolchain) = role.toolchain();
    Ok(RustFileMapperOwner {
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        spawn: spawn.spec(),
        files: FileOwnerFrame::new(segment, call, mapped.node_identity()),
        route,
        toolchain,
        toolchain_row,
        native_roots,
        mapped,
        args_original: input.original(),
        provider_original,
        out_dir: if ambiguous_out_dir { None } else { out_dir },
    })
}

pub(super) fn write_eager_file_frame(
    files: FileOwnerFrame,
    mapped: &AnalysisDepset,
    row: &mut GraphReceiptRecord<'_>,
    action: u32,
    coordinate: &impl Fn(&AnalysisArtifact) -> Option<(u32, u32)>,
) -> Result<(), GraphReceiptError> {
    if mapped.successors().any(|slot| {
        matches!(native_file_slot(slot, "Rust stdlib File"),
            Ok(NativeFileSlot::Direct(file @ AnalysisArtifact::Derived { .. })) if coordinate(file).is_none())
    }) {
        return Err(BINDING);
    }
    files.write(row, action, coordinate)
}

impl RustFileMapperOwner<'_> {
    pub(super) fn write(
        self,
        row: &mut GraphReceiptRecord<'_>,
        action: u32,
        coordinate: &impl Fn(&AnalysisArtifact) -> Option<(u32, u32)>,
        out_dir_work: &mut usize,
    ) -> Result<Option<[u32; 2]>, GraphReceiptError> {
        self.write_with_bounds(
            row,
            action,
            coordinate,
            out_dir_work,
            MAX_DESCRIPTORS,
            |files, mapped, row| write_eager_file_frame(files, mapped, row, action, coordinate),
        )
    }

    fn write_with_bounds(
        self,
        row: &mut GraphReceiptRecord<'_>,
        action: u32,
        coordinate: &impl Fn(&AnalysisArtifact) -> Option<(u32, u32)>,
        out_dir_work: &mut usize,
        descriptor_capacity: usize,
        write_files: impl FnOnce(
            FileOwnerFrame,
            &AnalysisDepset,
            &mut GraphReceiptRecord<'_>,
        ) -> Result<(), GraphReceiptError>,
    ) -> Result<Option<[u32; 2]>, GraphReceiptError> {
        write_files(self.files, self.mapped, row)?;
        row.field(4, |value| {
            value.record(1, |row| {
                row.field(1, |value| value.u32(self.route.source))?;
                row.field(2, |value| {
                    value.sequence(self.route.path().len(), |items| {
                        for &slot in self.route.path() {
                            items.item(|value| value.u32(slot))?;
                        }
                        Ok(())
                    })
                })
            })
        })?;
        let selected = self.toolchain.selected().ok_or(BINDING)?;
        row.field(5, |value| {
            value.record(1, |row| {
                row.field(1, |value| value.u32(self.toolchain_row))?;
                row.field(2, |value| write_key(value, self.toolchain.requested()))?;
                row.field(3, |value| write_key(value, self.toolchain.actual()))?;
                row.field(4, |value| write_label(value, selected.declaration()))?;
                row.field(5, |value| write_key(value, selected.implementation()))?;
                row.field(6, |value| {
                    write_key(value, selected.actual_implementation())
                })?;
                row.field(7, |value| value.text("rust_std"))
            })
        })?;
        row.field(6, |value| value.bytes(&self.native_roots))?;
        // By construction tag 3 denotes pinned _get_dirname and the exact
        // AddAll options above. Descriptor IDs are local to this proof and
        // include the original leaf aliases across both guarded roots.
        if !FileDescriptors::storage_bytes_for_capacity(descriptor_capacity)
            .is_some_and(|bytes| bytes <= 32 << 10)
        {
            return Err(GraphReceiptError::Limit(GraphReceiptLimit::Bytes));
        }
        let mut descriptors = FileDescriptors::with_capacity(descriptor_capacity);
        row.field(7, |value| {
            write_descriptor(value, self.args_original, self.mapped, &mut descriptors)
        })?;
        row.field(8, |value| match self.provider_original {
            None => value.absent(), // The selected immutable native slot still owns its typed Files.
            Some(root) => {
                value.present(|value| write_descriptor(value, root, self.mapped, &mut descriptors))
            }
        })?;
        let Some(operand) = self.out_dir else {
            return Ok(None);
        };
        const OUT_DIR_BYTES: usize = 5 * size_of::<u32>();
        const OUT_DIR_WORK: usize = 1 + MAX_MAPPER_SOURCE_ROWS;
        if !row.can_end_with_bytes_field(OUT_DIR_BYTES, OUT_DIR_WORK) {
            return Ok(None);
        }
        // Preserve the dirname frame even if the optional callable is foreign.
        *out_dir_work = OUT_DIR_WORK;
        if coordinate(operand.artifact) != Some((action, 0))
            || pinned_file_mapper(operand.mapper) != Some(PinnedFileMapper::OutDir)
        {
            return Ok(None);
        }
        let [segment, call] = operand.position;
        let descriptor = descriptor_ordinal(&mut descriptors, operand.original);
        // Field 9 binds the pinned OutDir recipe to its exact Args position,
        // owning action and output slot, and shared File descriptor domain.
        row.field(9, |value| {
            value.bytes_parts([
                &segment.to_be_bytes(),
                &call.to_be_bytes(),
                &action.to_be_bytes(),
                &0_u32.to_be_bytes(),
                &descriptor.to_be_bytes(),
            ])
        })?;
        Ok(Some(operand.position))
    }
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
fn mapper_spare(rows: usize) -> usize {
    // Keep the full reachable table, even if the source matched early,
    // plus the immutable call, callable and source lookups.
    if rows == 0 {
        return 0;
    }
    MAX_MAPPER_SOURCE_ROWS.saturating_sub(rows).saturating_sub(8)
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
pub(super) fn ordered_mapper_spare(mapper: &PublishedValueRef) -> usize {
    let PublishedNode::Function(function) = mapper.node() else {
        return 0;
    };
    mapper_spare(function.code.source.data().reachable.len())
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
fn stdlib_spare(slots: usize) -> usize {
    if !(1..=MAX_SLOTS).contains(&slots) {
        return 0;
    }
    3 * (MAX_SLOTS - slots)
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[test]
fn ordered_spare_visits_keep_used_slots_and_mapper_lookups() {
    assert_eq!(stdlib_spare(36), 276);
    assert_eq!(stdlib_spare(1), 3 * (MAX_SLOTS - 1));
    for slots in [0, MAX_SLOTS, MAX_SLOTS + 1, usize::MAX] {
        assert_eq!(stdlib_spare(slots), 0);
    }
    assert_eq!(mapper_spare(1), MAX_MAPPER_SOURCE_ROWS - 9);
    assert_eq!(mapper_spare(MAX_MAPPER_SOURCE_ROWS - 9), 1);
    for rows in [0, MAX_MAPPER_SOURCE_ROWS - 8, MAX_MAPPER_SOURCE_ROWS, usize::MAX] {
        assert_eq!(mapper_spare(rows), 0);
    }
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
impl<'a> RustFileMapperOwner<'a> {
    pub(super) fn stdlib_file_count(&self) -> usize {
        self.mapped.successors().len()
    }

    /// Settle only after the ordered probe proves both ranges. Until then
    /// OUT_DIR is only a candidate and its mapper may never be charged.
    pub(super) fn ordered_spare_visits(&self) -> usize {
        let Some(out_dir) = &self.out_dir else {
            return 0;
        };
        let [segment, call] = self.files.coordinate();
        let Some(RetainedCommandLineSegment::ArgsSnapshot(args)) =
            self.spawn.command_line().segments().get(segment)
        else {
            return 0;
        };
        let Some(RetainedArgCall::AddAll(vector)) = args.recipe().calls().get(call) else {
            return 0;
        };
        let RetainedVectorSource::Mapped { mapper, .. } = vector.source() else {
            return 0;
        };
        stdlib_spare(self.stdlib_file_count())
            + ordered_mapper_spare(mapper.published_callable())
            + ordered_mapper_spare(out_dir.mapper)
    }

    pub(super) fn range_coordinates(&self) -> ([usize; 2], Option<[usize; 2]>) {
        (
            self.files.coordinate(),
            self.out_dir
                .as_ref()
                .map(|out| out.position.map(|i| i as usize)),
        )
    }

    /// Write the shared File body once. The caller binds the action/declaration
    /// and settles `out_dir_work` under the same contract as `write`.
    /// Publish these roles only after the enclosing record and section finish.
    pub(super) fn write_observed_bindings(
        self,
        row: &mut GraphReceiptRecord<'_>,
        action: u32,
        coordinate: &impl Fn(&AnalysisArtifact) -> Option<(u32, u32)>,
        out_dir_work: &mut usize,
        member: Option<impl FnMut(&AnalysisArtifact) -> Result<(u32, u32), GraphReceiptError>>,
        phase: &mut super::RustcFileRoleProofPhase,
    ) -> Result<BoundRustcFileRoles<'a>, GraphReceiptError> {
        let spawn = self.spawn;
        let stdlib = (self.files.coordinate(), self.mapped);
        let out_dir = self
            .out_dir
            .as_ref()
            .map(|out| (out.position, out.artifact));
        *phase = super::RustcFileRoleProofPhase::Scratch;
        let compact = member.is_some();
        // admit proved the exact Args / provider / input occurrence, a single
        // native node of direct Files. Descriptor roots may still differ and
        // aliases may span them; reserve every possible distinct descriptor.
        let descriptor_capacity = if compact {
            direct_descriptor_capacity(
                self.mapped.successors().len(),
                self.provider_original.is_some(),
                self.out_dir.is_some(),
            )?
        } else {
            MAX_DESCRIPTORS
        };
        let (file_setup, _) = if compact {
            super::plain_file_owner::direct_definition_scratch()
        } else {
            super::plain_file_owner::definition_scratch()
        }?;
        let (descriptor_setup, _) = FileDescriptors::fresh_reservation_quote(descriptor_capacity)
            .ok_or(GraphReceiptError::Limit(GraphReceiptLimit::Bytes))?;
        row.charge_shape_visits(file_setup + descriptor_setup)?;
        *phase = super::RustcFileRoleProofPhase::OwnerBody;
        let written = self.write_with_bounds(
            row,
            action,
            coordinate,
            out_dir_work,
            descriptor_capacity,
            |files, mapped, row| match member {
                Some(member) => files.write_direct_coordinates(row, action, mapped, member),
                None => write_eager_file_frame(files, mapped, row, action, coordinate),
            },
        )?;
        let out_dir = out_dir
            .filter(|(position, _)| Some(*position) == written)
            .map(|(position, artifact)| (position.map(|i| i as usize), artifact));
        Ok(BoundRustcFileRoles {
            spawn,
            stdlib,
            out_dir,
        })
    }
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
fn direct_descriptor_capacity(files: usize, provider: bool, out_dir: bool) -> Result<usize, GraphReceiptError> {
    if !(1..=MAX_SLOTS).contains(&files) { return Err(SHAPE); }
    let capacity = (files + 1) * (1 + usize::from(provider)) + usize::from(out_dir);
    debug_assert!(capacity <= MAX_DESCRIPTORS);
    Ok(capacity)
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
fn check_compact_descriptor_aliases() {
    use std::sync::Arc;
    use slug_build_api_v2::{AnalysisValue, DepsetOrder};
    use slug_build_api_v2::published_value::*;
    use slug_query_v2::receipt::{GraphReceiptLimits, GraphReceiptVerb, GraphReceiptWriter};
    #[derive(Debug)]
    struct OriginalSlots;
    impl PublishedOriginalBinding for OriginalSlots {
        fn as_any(&self) -> &dyn std::any::Any { self }
        fn root_count(&self) -> usize { 5 }
        fn imported_arenas(&self) -> &[PublishedValueArena] { &[] }
    }
    let values = ["@@//:first", "@@//:second"].map(|label| AnalysisValue::artifact(
        AnalysisArtifact::Source(CanonicalLabel::parse(label).unwrap()),
    ));
    let depset = AnalysisDepset::new(DepsetOrder::Default, values.to_vec(), vec![]).unwrap();
    let mut builder = PublishedValueArenaBuilder::new();
    let args = builder.reserve().unwrap();
    let provider = builder.reserve().unwrap();
    let [shared, left, right] = [0,1,1].map(|index| {
        let leaf = builder.reserve().unwrap();
        builder.set_source_artifact(leaf, &values[index]).unwrap();
        builder.set_original_slot(leaf, PublishedRootSlot::new(leaf.index()).unwrap()).unwrap();
        leaf
    });
    for (root, second) in [(args,left),(provider,right)] {
        builder.set_depset(root, depset.order(), AnalysisValueType::Artifact, depset.depth(), depset.occurrence(),
            &[PublishedDepsetInput::direct(PublishedEdge::Local(shared)), PublishedDepsetInput::direct(PublishedEdge::Local(second))]).unwrap();
        builder.set_original_slot(root, PublishedRootSlot::new(root.index()).unwrap()).unwrap();
    }
    let arena = builder.seal(Arc::new(OriginalSlots)).unwrap();
    let [args, provider, shared, left, right] = [args,provider,shared,left,right].map(|id| arena.value(id).unwrap());
    let prove = |capacity: usize, visits: usize| {
        let work = FileDescriptors::fresh_reservation_quote(capacity).unwrap().0;
        let mut writer = GraphReceiptWriter::new(GraphReceiptVerb::Aquery, "file_descriptors",
            GraphReceiptLimits::new(1, visits, 4096, 16)).unwrap();
        writer.record(3, |row| {
            row.charge_shape_visits(work)?;
            let mut ids = FileDescriptors::with_capacity(capacity);
            row.field(1, |value| write_descriptor(value, &args, &depset, &mut ids))?;
            row.field(2, |value| write_descriptor(value, &provider, &depset, &mut ids))?;
            assert_eq!(ids.len(), 5);
            for (ordinal, value) in [&args,&shared,&left,&provider,&right].into_iter().enumerate() {
                assert_eq!(ids.get_index_of(&value.identity()), Some(ordinal));
            }
            Ok(())
        })?;
        writer.finish()
    };
    let bound = direct_descriptor_capacity(2,true,false).unwrap();
    let old = prove(MAX_DESCRIPTORS,8192).unwrap();
    let compact = prove(bound,8192).unwrap();
    assert_eq!((old.sha256,old.encoded_bytes), (compact.sha256,compact.encoded_bytes));
    assert_eq!(old.visits - compact.visits, FileDescriptors::fresh_reservation_quote(MAX_DESCRIPTORS).unwrap().0 - FileDescriptors::fresh_reservation_quote(bound).unwrap().0);
    assert_eq!(prove(bound,compact.visits).unwrap().sha256, compact.sha256);
    assert_eq!(prove(bound,compact.visits-1), Err(GraphReceiptError::Limit(GraphReceiptLimit::Visits)));
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
pub(super) struct BoundRustcFileRoles<'a> {
    spawn: &'a SpawnSpec,
    stdlib: ([usize; 2], &'a AnalysisDepset),
    out_dir: Option<([usize; 2], &'a AnalysisArtifact)>,
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[derive(Debug, Eq, PartialEq)]
pub(super) enum RenderedRustcFileRole {
    StdlibSpawnInput { files: usize, directories: usize },
    PrimaryOutDir,
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
const ROLE_RANGE: GraphReceiptError = GraphReceiptError::Unsupported("rustc_file_role_range");

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
impl BoundRustcFileRoles<'_> {
    /// The caller supplies the ordinary observer's exact range for this
    /// coordinate and binds its forced parameter interval to the File body.
    pub(super) fn verify_range_with_members(
        &self, observed: &ObservedSpawnArguments<'_>, coordinate: [usize; 2],
        range: std::ops::Range<usize>, work: &mut usize,
        visit: impl FnMut(&AnalysisArtifact, u16, &mut usize) -> Result<(),GraphReceiptError>,
    ) -> Result<RenderedRustcFileRole, GraphReceiptError> {
        if !observed.execution_directories_for(self.spawn) {
            return Err(ROLE_RANGE);
        }
        let segment = coordinate[0];
        let next = segment.checked_add(1).ok_or(ROLE_RANGE)?;
        let bounds = observed.segment_ends().get(segment).zip(observed.segment_ends().get(next));
        if !bounds.is_some_and(|(&start, &end)| (start..end).contains(&range.start) && range.end <= end) {
            return Err(ROLE_RANGE);
        }
        let words = observed.argv().get(range).ok_or(ROLE_RANGE)?;
        if coordinate == self.stdlib.0 {
            return verify_stdlib_words_with_members(self.stdlib.1, words, work, visit);
        }
        let (position, artifact) = self.out_dir.ok_or(ROLE_RANGE)?;
        if coordinate != position {
            return Err(ROLE_RANGE);
        }
        verify_out_dir_words(artifact, words, work)
    }
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
fn checked_role_dirname(file: &AnalysisArtifact, work: &mut usize) -> Result<String, GraphReceiptError> {
    let parts = file.path_parts();
    let bytes = parts.as_slice().iter().try_fold(0usize, |total, part| {
        total.checked_add(part.len()).filter(|&size| size <= super::MAX_PATH_BYTES)
    }).ok_or(GraphReceiptError::Limit(GraphReceiptLimit::Bytes))?;
    // The existing File dirname projection owns at most one path and one
    // directory string, both bounded before either allocation.
    charge(work, 1 + bytes.div_ceil(64))?;
    let dirname = file.dirname();
    if dirname.is_empty() || dirname.bytes().any(|byte| matches!(byte, 0 | b'\r' | b'\n')) {
        return Err(ROLE_RANGE);
    }
    Ok(dirname)
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
fn stdlib_dirname<'a>(
    file: &'a AnalysisArtifact,
    work: &mut usize,
) -> Result<std::borrow::Cow<'a, str>, GraphReceiptError> {
    use std::borrow::Cow;

    let AnalysisArtifact::Derived { output, .. } = file else {
        return checked_role_dirname(file, work).map(Cow::Owned);
    };
    let path = output.path();
    if path.len() > super::MAX_PATH_BYTES {
        return Err(GraphReceiptError::Limit(GraphReceiptLimit::Bytes));
    }
    // Preserve the original local reservation. For a repeated directory
    // only the leaf and final slash need to be scanned before comparison.
    charge(work, 1 + path.len().div_ceil(64))?;
    let dirname = match path.rsplit_once('/') {
        Some((_, "")) => return Err(ROLE_RANGE),
        Some(("", _)) => "/",
        Some((parent, _)) => parent,
        None => ".",
    };
    Ok(Cow::Borrowed(dirname))
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
fn verify_stdlib_words(
    files: &AnalysisDepset, words: &[String], work: &mut usize,
) -> Result<RenderedRustcFileRole, GraphReceiptError> {
    verify_stdlib_words_with_members(files,words,work,|_,_,_|Ok(()))
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
pub(super) fn verify_stdlib_words_with_members(
    files: &AnalysisDepset,
    words: &[String],
    work: &mut usize,
    mut visit: impl FnMut(&AnalysisArtifact, u16, &mut usize) -> Result<(), GraphReceiptError>,
) -> Result<RenderedRustcFileRole, GraphReceiptError> {
    let slots = files.successors();
    let file_count = slots.len();
    if files.order() != slug_build_api_v2::DepsetOrder::Default
        || !(1..=MAX_SLOTS).contains(&file_count)
        || words.is_empty() || words.len() > 2 * file_count || words.len() % 2 != 0
    {
        return Err(ROLE_RANGE);
    }
    let mut consumed = 0;
    for slot in slots {
        let NativeFileSlot::Direct(file) = native_file_slot(slot, "Rust stdlib File")? else {
            return Err(ROLE_RANGE);
        };
        let dirname = stdlib_dirname(file, work)?;
        // The admitted default-order row has only direct Files. Removing a
        // repeated File cannot change the first occurrence of its directory.
        // The already verified output prefix supplies the deduplication keys.
        let mut seen = None;
        for (group,pair) in words[..consumed].chunks_exact(2).enumerate() {
            charge(work, 1 + dirname.len().min(pair[1].len()).div_ceil(64))?;
            if pair[1] == dirname.as_ref() {
                seen = Some(group);
                break;
            }
        }
        if let Some(group)=seen {
            visit(file,group as u16,work)?;
            continue;
        }
        // Every repeated group above matched the exact bytes of an
        // earlier directory whose first occurrence passed this check.
        if dirname.is_empty() || dirname.bytes().any(|byte| matches!(byte, 0 | b'\r' | b'\n')) {
            return Err(ROLE_RANGE);
        }
        let [flag, operand] = words.get(consumed..consumed + 2).ok_or(ROLE_RANGE)? else {
            return Err(ROLE_RANGE);
        };
        charge(work, 1 + dirname.len().min(operand.len()).div_ceil(64))?;
        if flag != "-L" || operand != dirname.as_ref() {
            return Err(ROLE_RANGE);
        }
        visit(file,(consumed/2) as u16,work)?;
        consumed += 2;
    }
    if consumed != words.len() {
        return Err(ROLE_RANGE);
    }
    Ok(RenderedRustcFileRole::StdlibSpawnInput { files: file_count, directories: consumed / 2 })
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
fn verify_out_dir_words(
    primary: &AnalysisArtifact,
    words: &[String],
    work: &mut usize,
) -> Result<RenderedRustcFileRole, GraphReceiptError> {
    let [word] = words else { return Err(ROLE_RANGE) };
    let directory = word.strip_prefix("--out-dir=").ok_or(ROLE_RANGE)?;
    let expected = checked_role_dirname(primary, work)?;
    charge(work, 1 + expected.len().min(directory.len()).div_ceil(64))?;
    if directory != expected {
        return Err(ROLE_RANGE);
    }
    Ok(RenderedRustcFileRole::PrimaryOutDir)
}

fn write_key(
    value: GraphReceiptValue<'_>,
    key: &ConfiguredTargetKey,
) -> Result<WrittenGraphValue, GraphReceiptError> {
    let configuration = key.configuration().slug_configuration().ok_or(BINDING)?;
    value.record(1, |row| {
        row.field(1, |value| write_label(value, key.label()))?;
        row.field(2, |value| {
            value.bytes(configuration.projection().as_bytes())
        })?;
        row.field(3, |value| value.boolean(key.should_apply_rule_transition()))?;
        row.field(4, |value| match key.toolchain_execution_platform() {
            Some(platform) => value.present(|value| write_label(value, platform)),
            None => value.absent(),
        })
    })
}

fn descriptor_ordinal(
    ids: &mut SmallMap<PublishedValueIdentity, ()>,
    value: &PublishedValueRef,
) -> u32 {
    let key = value.identity();
    if let Some(id) = ids.get_index_of(&key) {
        return id as u32;
    }
    let ordinal = ids.len() as u32;
    ids.insert(key, ());
    ordinal
}

fn write_descriptor(
    value: GraphReceiptValue<'_>,
    root: &PublishedValueRef,
    native: &AnalysisDepset,
    ids: &mut SmallMap<PublishedValueIdentity, ()>,
) -> Result<WrittenGraphValue, GraphReceiptError> {
    let PublishedNode::Depset(set) = root.node() else {
        return Err(BINDING);
    };
    if root.original_slot().is_none()
        || set.element_type != AnalysisValueType::Artifact
        || set.order != native.order()
        || set.depth != native.depth()
        || set.occurrence != native.occurrence()
    {
        return Err(BINDING);
    }
    let slots = root.arena().depset_inputs(set).map_err(|_| BINDING)?;
    if slots.len() != native.successors().len() || slots.len() > MAX_SLOTS {
        return Err(BINDING);
    }
    value.record(1, |row| {
        row.field(1, |value| value.u32(descriptor_ordinal(ids, root)))?;
        row.field(2, |value| value.sequence(slots.len(), |items| {
            for (slot, native_slot) in slots.iter().zip(native.successors()) {
                if slot.is_transitive() {
                    return Err(BINDING);
                }
                let NativeFileSlot::Direct(native_file) = native_file_slot(native_slot, "Rust stdlib File")? else {
                    return Err(BINDING);
                };
                let leaf = root.arena().resolve(slot.edge()).map_err(|_| BINDING)?;
                let atom = match leaf.node() {
                    PublishedNode::SourceArtifact(source) => leaf.arena().source_artifact(source).map_err(|_| BINDING)?,
                    PublishedNode::Native(atom) => atom.value(),
                    _ => return Err(BINDING),
                };
                if !matches!(atom.kind(), AnalysisValueKind::Artifact(file) if file == native_file) {
                    return Err(BINDING);
                }
                items.item(|value| value.u32(descriptor_ordinal(ids, &leaf)))?;
            }
            Ok(())
        }))
    })
}

fn exact_stdlib_binding(expected: &AnalysisDepset, candidate: &AnalysisDepset) -> bool {
    expected.shares_occurrence_with(candidate) && same_pinned_stdlib_file_slots(expected, candidate)
}

#[test]
fn pinned_out_dir_requires_exact_options_and_primary_file() {
    let root = crate::runtime::configured_output::test_root();
    let owner = |label| {
        AnalysisConfiguredTargetKey::new(
            CanonicalLabel::parse(label).unwrap(),
            root.configuration().canonical_bytes(),
        )
    };
    let local = owner("@@//:owner");
    let primary = ActionOutput::new(root.clone(), "same/primary", ActionOutputKind::File);
    let sibling = ActionOutput::new(root.clone(), "same/sibling", ActionOutputKind::File);
    let directory = ActionOutput::new(root.clone(), "same/primary", ActionOutputKind::Directory);
    let file = |owner, output| AnalysisArtifact::Derived { owner, output };
    assert!(is_primary_file(
        &file(local.clone(), primary.clone()),
        &local,
        &primary
    ));
    assert!(!is_primary_file(
        &file(owner("@@//:foreign"), primary.clone()),
        &local,
        &primary
    ));
    assert!(!is_primary_file(
        &file(local.clone(), sibling),
        &local,
        &primary
    ));
    assert!(!is_primary_file(
        &file(local.clone(), directory.clone()),
        &local,
        &directory
    ));

    let options = RetainedVectorOptions {
        arg_name: None,
        format_each: Some("--out-dir=%s".into()),
        before_each: None,
        join_with: None,
        format_joined: None,
        omit_if_empty: true,
        uniquify: false,
        expand_directories: false,
        terminate_with: None,
    };
    assert!(out_dir_options(&options));
    assert!(!out_dir_options(&RetainedVectorOptions {
        expand_directories: true,
        ..options.clone()
    }));
    assert!(!out_dir_options(&RetainedVectorOptions {
        uniquify: true,
        ..options.clone()
    }));
    assert!(!out_dir_options(&RetainedVectorOptions {
        format_each: Some("--out-dir %s".into()),
        ..options
    }));
}

#[test]
fn pinned_stdlib_role_uses_the_selected_type_and_exact_spawn_input() {
    use slug_analysis_v2::{ConfigurationKey, ConfiguredToolchainSelection};
    use slug_build_api_v2::{
        AnalysisDepsetSuccessor, AnalysisValue, DepsetOrder, ProviderIdentity, ProviderOccurrence,
        RetainedArtifactInputs,
    };

    let output = crate::runtime::configured_output::test_root();
    let config = ConfigurationKey::from_slug(output.configuration().clone());
    let key = |label| ConfiguredTargetKey::new(CanonicalLabel::parse(label).unwrap(), config.clone());
    let leaves = || {
        ["@@//:stdlib.rlib", "@@//:stdlib_metadata.rlib"]
            .into_iter()
            .map(|label| {
                AnalysisValue::artifact(AnalysisArtifact::Source(
                    CanonicalLabel::parse(label).unwrap(),
                ))
            })
            .collect()
    };
    let provider_files = AnalysisDepset::new(DepsetOrder::Default, leaves(), vec![]).unwrap();
    let foreign = AnalysisDepset::new(DepsetOrder::Default, leaves(), vec![]).unwrap();
    let input = AnalysisDepset::new_with_occurrence(
        provider_files.occurrence(), DepsetOrder::Default, leaves(), vec![],
    ).unwrap();
    let rows = |files: &AnalysisDepset| {
        let row = |name, fields| {
            ConfiguredToolchainContextRow::new(
                key(name),
                key(name),
                true,
                Some(ConfiguredToolchainSelection::new(
                    key("@@//:rust_toolchain").label().clone(),
                    key("@@//:rust_impl"),
                    key("@@//:rust_impl"),
                    ProviderOccurrence::new(
                        ProviderIdentity::builtin("ToolchainInfo"),
                        [("rust_std", AnalysisValue::depset(fields))],
                    ),
                )),
            )
        };
        [
            row("@@foreign+//rust:toolchain_type", foreign.clone()),
            row("@@rules_rust+//rust:toolchain_type", files.clone()),
        ]
    };
    let spawn_inputs = |file_set| ArtifactInputs::new(vec![
        slug_build_api_v2::ArtifactInputSource::Depset(RetainedArtifactInputs::new(file_set).unwrap()),
    ]);
    let containing = AnalysisDepset::new(
        DepsetOrder::Default,
        vec![AnalysisValue::artifact(AnalysisArtifact::Source(
            CanonicalLabel::parse("@@//:extra.rlib").unwrap(),
        ))],
        vec![input.clone()],
    ).unwrap();
    let slot = containing.successors().position(|successor| {
        matches!(successor, AnalysisDepsetSuccessor::Transitive(child)
            if child.node_identity() == input.node_identity())
    }).unwrap() as u32;
    let input = spawn_inputs(containing);
    let correct = rows(&provider_files);
    let mut remaining = 8192;
    let exact = PinnedStdlibRole::select(&correct, &input, &mut remaining).unwrap();
    assert_eq!(exact.toolchain().0, 1);
    assert!(std::ptr::eq(exact.toolchain().1, &correct[1]));
    let role = exact.bind(&provider_files, &mut remaining).unwrap();
    assert_eq!(role.route.source, 0);
    assert_eq!(role.route.path(), &[slot]);
    assert_eq!(role.native_roots, [0, 1, 0]);
    assert_eq!(
        exact.bind(&foreign, &mut remaining).err(),
        Some(BINDING),
    );
    assert!(PinnedStdlibRole::select(&correct[..1], &input, &mut remaining).is_err());
    let wrong = rows(&foreign);
    let wrong = PinnedStdlibRole::select(&wrong, &input, &mut remaining).unwrap();
    // The equally spelled File in the selected field cannot substitute for
    // its independently allocated occurrence in the action's SpawnInput.
    assert_eq!(
        wrong.bind(&foreign, &mut remaining).err(),
        Some(GraphReceiptError::Unsupported("input_occurrence_absent")),
    );
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
pub(super) fn check_stdlib_member_groups() {
    super::plain_file_owner::check_direct_definition_sizing();
    assert_eq!(direct_descriptor_capacity(36,true,true),Ok(75));
    assert_eq!(direct_descriptor_capacity(36,false,true),Ok(38));
    assert_eq!(direct_descriptor_capacity(MAX_SLOTS,true,true),Ok(MAX_DESCRIPTORS));
    assert!(direct_descriptor_capacity(0,true,true).is_err());
    assert!(direct_descriptor_capacity(MAX_SLOTS+1,true,true).is_err());
    assert!(FileDescriptors::fresh_reservation_quote(75).unwrap().0 < FileDescriptors::fresh_reservation_quote(MAX_DESCRIPTORS).unwrap().0);
    check_compact_descriptor_aliases();
    use slug_build_api_v2::{AnalysisValue, DepsetOrder};
    let file=|label|AnalysisValue::artifact(AnalysisArtifact::Source(CanonicalLabel::parse(label).unwrap()));
    let members=[file("@@//z:first"),file("@@foreign+//a:one"),file("@@//z:other")];
    let stdlib=AnalysisDepset::new(DepsetOrder::Default,members.to_vec(),vec![]).unwrap();
    let words=["-L","z","-L","external/foreign+/a"].map(str::to_owned);
    let mut groups=Vec::new();
    assert_eq!(verify_stdlib_words_with_members(&stdlib,&words,&mut 1024,|file,group,_| {
        groups.push((file.dirname(),group)); Ok(())
    }),Ok(RenderedRustcFileRole::StdlibSpawnInput {files:3,directories:2}));
    assert_eq!(groups,[("z".to_owned(),0),("external/foreign+/a".to_owned(),1),("z".to_owned(),0)]);
    let mut calls=0;
    assert!(verify_stdlib_words_with_members(&stdlib,&words,&mut 1024,|_,_,_| {
        calls+=1; if calls==2 {Err(ROLE_RANGE)} else {Ok(())}
    }).is_err());
    assert_eq!(calls,2);
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[test]
fn stdlib_directory_reuse_requires_exact_nonempty_derived_members() {
    use slug_build_api_v2::AnalysisValue;
    use slug_build_api_v2::DepsetOrder;

    let root = crate::runtime::configured_output::test_root();
    let owner = AnalysisConfiguredTargetKey::new(
        CanonicalLabel::parse("@@//:stdlib").unwrap(),
        root.configuration().canonical_bytes(),
    );
    let file = |name: &str| AnalysisArtifact::Derived {
        owner: owner.clone(),
        output: ActionOutput::new(root.clone(), name, ActionOutputKind::File),
    };
    let first = file("λ/lib1");
    let second = file("λ/lib2");
    let words = ["-L".to_owned(), first.dirname()];
    let verify = |second: AnalysisArtifact, work: &mut usize| {
        let files = AnalysisDepset::new(
            DepsetOrder::Default,
            vec![
                AnalysisValue::artifact(first.clone()),
                AnalysisValue::artifact(second),
            ],
            vec![],
        )
        .unwrap();
        verify_stdlib_words(&files, &words, work)
    };
    let cost = 2 * (2 + first.path().len().div_ceil(64) + words[1].len().div_ceil(64));
    let mut left = cost;
    assert!(verify(second.clone(), &mut left).is_ok());
    assert_eq!(left, 0);
    assert_eq!(
        verify(second, &mut (cost - 1)),
        Err(GraphReceiptError::Limit(GraphReceiptLimit::Visits))
    );
    for other in ["λ/", "λ/sub/lib", "λ2/lib", "λ\n/lib"] {
        assert_eq!(verify(file(other), &mut 1024), Err(ROLE_RANGE));
    }
    assert_eq!(
        verify(file(&"x".repeat(super::MAX_PATH_BYTES)), &mut 1024),
        Err(GraphReceiptError::Limit(GraphReceiptLimit::Bytes))
    );
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[test]
fn rendered_rustc_file_roles_require_exact_order_and_primary_parent() {
    use slug_build_api_v2::{AnalysisValue, DepsetOrder};
    let file = |label| AnalysisValue::artifact(AnalysisArtifact::Source(
        CanonicalLabel::parse(label).unwrap(),
    ));
    let members = [file("@@//z:first"), file("@@foreign+//a:one"), file("@@//z:other")];
    let stdlib = AnalysisDepset::new(DepsetOrder::Default, members.to_vec(), vec![]).unwrap();
    let valid = ["-L", "z", "-L", "external/foreign+/a"].map(str::to_owned);
    let mut work = 1024;
    let expected = Ok(RenderedRustcFileRole::StdlibSpawnInput { files: 3, directories: 2 });
    assert_eq!(verify_stdlib_words(&stdlib, &valid, &mut work), expected);
    let mut exact = 1024 - work;
    assert_eq!(verify_stdlib_words(&stdlib, &valid, &mut exact), expected);
    assert_eq!(exact, 0);
    assert_eq!(verify_stdlib_words(&stdlib, &valid, &mut (1024 - work - 1)),
        Err(GraphReceiptError::Limit(GraphReceiptLimit::Visits)));
    for wrong in [
        vec!["-L", "external/foreign+/a", "-L", "z"],
        vec!["-L", "z", "-L", "z", "-L", "external/foreign+/a"],
        vec!["-Ldependency=z", "-L", "external/foreign+/a"],
        vec!["-L", "z"],
    ] {
        assert_eq!(verify_stdlib_words(&stdlib, &wrong.into_iter().map(str::to_owned).collect::<Vec<_>>(),
            &mut 1024), Err(ROLE_RANGE));
    }
    let topological = AnalysisDepset::new(DepsetOrder::Topological, members.to_vec(), vec![]).unwrap();
    assert_eq!(verify_stdlib_words(&topological, &valid, &mut 1024), Err(ROLE_RANGE));

    let root = crate::runtime::configured_output::test_root();
    let owner = AnalysisConfiguredTargetKey::new(
        CanonicalLabel::parse("@@//:rustc").unwrap(), root.configuration().canonical_bytes(),
    );
    let primary = AnalysisArtifact::Derived {
        owner,
        output: ActionOutput::new(root, "same/primary.rlib", ActionOutputKind::File),
    };
    let directory = primary.dirname();
    assert_eq!(verify_out_dir_words(&primary, &[format!("--out-dir={directory}")], &mut 1024),
        Ok(RenderedRustcFileRole::PrimaryOutDir));
    assert_eq!(verify_out_dir_words(&primary, &[format!("--out-dir={directory}/elsewhere")],
        &mut 1024), Err(ROLE_RANGE));
    assert_eq!(verify_out_dir_words(&primary, &["--out-dir".to_owned(), directory], &mut 1024),
        Err(ROLE_RANGE));
}

#[test]
fn exact_native_file_slots_do_not_substitute_occurrence_or_order() {
    use slug_build_api_v2::AnalysisValue;
    use slug_build_api_v2::DepsetOrder;
    let leaf = |label| {
        AnalysisValue::artifact(AnalysisArtifact::Source(
            CanonicalLabel::parse(label).unwrap(),
        ))
    };
    let values = [leaf("@@//:first"), leaf("@@//:second")];
    let native = AnalysisDepset::new(DepsetOrder::Default, values.to_vec(), vec![]).unwrap();
    let independent = AnalysisDepset::new(DepsetOrder::Default, values.to_vec(), vec![]).unwrap();
    assert!(same_pinned_stdlib_file_slots(&native, &independent));
    assert!(!exact_stdlib_binding(&native, &independent));
    let projected = AnalysisDepset::new_with_occurrence(
        native.occurrence(),
        DepsetOrder::Default,
        values.to_vec(),
        vec![],
    )
    .unwrap();
    assert_ne!(native.node_identity(), projected.node_identity());
    assert!(exact_stdlib_binding(&native, &projected));
    let swapped = AnalysisDepset::new_with_occurrence(
        native.occurrence(),
        DepsetOrder::Default,
        values.into_iter().rev().collect(),
        vec![],
    )
    .unwrap();
    assert!(native.shares_occurrence_with(&swapped));
    assert!(!exact_stdlib_binding(&native, &swapped));
}

pub(in crate::runtime) fn same_pinned_stdlib_file_slots(
    left: &slug_build_api_v2::AnalysisDepset,
    right: &slug_build_api_v2::AnalysisDepset,
) -> bool {
    use slug_build_api_v2::ActionOutputKind;
    use slug_build_api_v2::AnalysisArtifact;

    use crate::runtime::file_depset_graph::NativeFileSlot;
    use crate::runtime::file_depset_graph::native_file_slot;

    let (left_slots, right_slots) = (left.successors(), right.successors());
    left.order() == right.order()
        && left.element_type() == right.element_type()
        && left.depth() == right.depth()
        && left_slots.len() == right_slots.len()
        && (1..=128).contains(&left_slots.len())
        && left_slots.zip(right_slots).all(|(left, right)| {
            match (
                native_file_slot(left, "stdlib File"),
                native_file_slot(right, "stdlib File"),
            ) {
                (Ok(NativeFileSlot::Direct(left)), Ok(NativeFileSlot::Direct(right))) => {
                    left == right
                        && match left {
                            AnalysisArtifact::Source(_) => true,
                            AnalysisArtifact::Derived { output, .. } => {
                                output.kind() == ActionOutputKind::File
                            }
                            AnalysisArtifact::WorkspaceStatus(_) => false,
                        }
                }
                _ => false,
            }
        })
}

pub(in crate::runtime) struct PinnedStdlibInputRoute {
    pub(in crate::runtime) source: u32,
    slots: [u32; 16],
    depth: usize,
}

impl PinnedStdlibInputRoute {
    pub(in crate::runtime) fn path(&self) -> &[u32] {
        &self.slots[..self.depth]
    }
}

pub(in crate::runtime) fn pinned_stdlib_declared_input(
    inputs: &slug_build_api_v2::ArtifactInputs,
    expected: &AnalysisDepset,
    remaining: &mut usize,
) -> Result<(PinnedStdlibInputRoute, slug_build_api_v2::AnalysisDepset), &'static str> {
    use slug_build_api_v2::AnalysisDepsetNodeIdentity;
    use slug_build_api_v2::AnalysisDepsetSuccessor;
    use slug_build_api_v2::ArtifactInputSource;
    use starlark_map::small_map::SmallMap;

    const MAX_NODES: usize = 1024;
    const MAX_WORK: usize = 8192;
    const MAX_SCRATCH: usize = 128 << 10;
    // A root stores (None, input-source ordinal). Descendants store
    // (parent node ordinal, raw parent successor slot).
    type Nodes = SmallMap<AnalysisDepsetNodeIdentity, (Option<u32>, u32)>;

    let sources = inputs.sources();
    charge(remaining, sources.len()).map_err(|_| "input_visit_limit")?;
    if sources.len() > 32
        || !Nodes::storage_bytes_for_capacity(MAX_NODES).is_some_and(|n| n <= MAX_SCRATCH)
    {
        return Err("input_src_limit");
    }
    let mut nodes = Nodes::with_capacity(MAX_NODES);
    let register = |nodes: &mut Nodes, key, parent, slot| {
        if !nodes.contains_key(&key) {
            if nodes.len() == MAX_NODES {
                return Err("input_node_limit");
            }
            nodes.insert(key, (parent, slot));
        }
        Ok(())
    };
    for (source, root) in sources.iter().enumerate() {
        if let ArtifactInputSource::Depset(root) = root {
            register(
                &mut nodes,
                root.retained_depset().node_identity(),
                None,
                source as u32,
            )?;
        }
    }
    let mut ordinal = 0;
    let mut work = MAX_WORK;
    while let Some((key, _)) = nodes.get_index(ordinal) {
        let depset = key.depset().clone();
        work = work.checked_sub(1).ok_or("input_visit_limit")?;
        charge(remaining, 1).map_err(|_| "input_visit_limit")?;
        if depset.shares_occurrence_with(expected) {
            let mut slots = [0; 16];
            let mut depth = 0;
            let mut hop = ordinal;
            let source = loop {
                let (_, &(parent, slot)) = nodes.get_index(hop).expect("registered input route");
                let Some(parent) = parent else {
                    break slot;
                };
                *slots.get_mut(depth).ok_or("input_route_depth_limit")? = slot;
                depth += 1;
                hop = parent as usize;
            };
            slots[..depth].reverse();
            return Ok((
                PinnedStdlibInputRoute {
                    source,
                    slots,
                    depth,
                },
                depset,
            ));
        }
        let slots = depset.successors();
        // An implicit direct row has no transitive slots to open.
        if !depset.has_implicit_direct_successors() {
            work = work.checked_sub(slots.len()).ok_or("input_visit_limit")?;
            charge(remaining, slots.len()).map_err(|_| "input_visit_limit")?;
            for (slot, successor) in slots.enumerate() {
                if let AnalysisDepsetSuccessor::Transitive(child) = successor {
                    register(
                        &mut nodes,
                        child.node_identity(),
                        Some(ordinal as u32),
                        slot as u32,
                    )?;
                }
            }
        }
        ordinal += 1;
    }
    Err("input_occurrence_absent")
}
