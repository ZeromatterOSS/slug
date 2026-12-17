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
const MAX_SLOTS: usize = 128;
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
        charge(remaining, toolchains.len())?;
        let mut requested = toolchains.iter().enumerate().filter(|(_, row)| {
            let label = row.requested().label();
            label.package() == TOOLCHAIN.package() && label.target() == TOOLCHAIN.target()
        });
        let (toolchain_row, toolchain) = requested.next().ok_or(BINDING)?;
        if requested.next().is_some() {
            return Err(BINDING);
        }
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

impl RustFileMapperOwner<'_> {
    pub(super) fn write(
        self,
        row: &mut GraphReceiptRecord<'_>,
        action: u32,
        coordinate: &impl Fn(&AnalysisArtifact) -> Option<(u32, u32)>,
        out_dir_work: &mut usize,
    ) -> Result<Option<[u32; 2]>, GraphReceiptError> {
        if self.mapped.successors().any(|slot| {
            matches!(native_file_slot(slot, "Rust stdlib File"),
                Ok(NativeFileSlot::Direct(file @ AnalysisArtifact::Derived { .. })) if coordinate(file).is_none())
        }) {
            return Err(BINDING);
        }
        self.files.write(row, action, coordinate)?;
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
        type Descriptors = SmallMap<PublishedValueIdentity, ()>;
        const MAX_DESCRIPTORS: usize = 2 * (MAX_SLOTS + 1) + 1;
        if !Descriptors::storage_bytes_for_capacity(MAX_DESCRIPTORS)
            .is_some_and(|bytes| bytes <= 32 << 10)
        {
            return Err(GraphReceiptError::Limit(GraphReceiptLimit::Bytes));
        }
        let mut descriptors = Descriptors::with_capacity(MAX_DESCRIPTORS);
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
