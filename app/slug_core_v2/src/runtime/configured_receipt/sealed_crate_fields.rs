//! Exact frozen CrateInfo shells and edge-free fields from the sealed provider.

use slug_build_api_v2::AnalysisArtifact;
use slug_build_api_v2::AnalysisDepsetNodeIdentity;
use slug_build_api_v2::AnalysisDepsetOccurrence;
use slug_build_api_v2::AnalysisValueKind;
use slug_build_api_v2::AnalysisValueType;
use slug_build_api_v2::DepsetOrder;
use slug_build_api_v2::ProviderOccurrence;
use slug_build_api_v2::published_value::PublishedNode;
use slug_build_api_v2::published_value::PublishedValueError;
use slug_build_api_v2::published_value::PublishedValueRef;
use slug_build_api_v2::published_value::SealedOccurrenceResolver;
use slug_query_v2::receipt::GraphReceiptError;
use slug_query_v2::receipt::GraphReceiptLimit;
use slug_query_v2::receipt::GraphReceiptValue;
use starlark_map::small_map::SmallMap;

use super::PENDING_CRATE_FIELDS;
use super::Written;
use super::label_components;
use super::write_crate_label;

const MAX_ORIGINALS: usize = 8_192;
const MAX_DEPSET_OCCURRENCES: usize = 2_048;
const MAX_REPLAY_WORK: usize = 262_144;
const MAX_SCRATCH: usize = 3 << 20;
type Depsets = SmallMap<AnalysisDepsetOccurrence, ()>;
type FileNodes = SmallMap<AnalysisDepsetNodeIdentity, ()>;
const MAX_SOURCE_MEMBERS_PER_FIELD: usize = 256;
const MAX_SOURCE_MEMBERS: usize = 2_048;
const MAX_SOURCE_PROBES: usize = 8_192;
const MAX_SOURCE_ENCODED_BYTES: usize = 512 << 10;
const MAX_SOURCE_FRAME_BYTES: usize =
    MAX_SOURCE_MEMBERS_PER_FIELD * std::mem::size_of::<SourceTarget>();

#[derive(Default)]
pub(super) struct SealedCrateFields(Option<Originals>);

struct Originals {
    resolver: SealedOccurrenceResolver,
    depsets: Depsets,
    file_nodes: FileNodes,
    source_probes: usize,
    source_members: usize,
    source_bytes: usize,
}

#[derive(Default)]
pub(super) struct CrateOriginalFrame {
    shell: Option<(u32, bool)>,
    covered: u64,
    fields: [[u8; 10]; PENDING_CRATE_FIELDS.len()],
    count: usize,
    source_targets: Option<(usize, SourceTargets)>,
}

impl CrateOriginalFrame {
    pub(super) fn covered(&self) -> u64 {
        self.covered
    }

    pub(super) fn has_evidence(&self) -> bool {
        self.shell.is_some() || self.covered != 0
    }

    pub(super) fn write(&self, value: GraphReceiptValue<'_>) -> Written {
        let (shell, schema) = self.shell.unwrap_or((u32::MAX, false));
        // One optional shell and one ordered fixed-width row for each bit in
        // the supplemental mask. Dict rows have no typed depset ordinal.
        let source_bit = self
            .source_targets
            .as_ref()
            .map_or(0, |(slot, _)| 1 << slot);
        let scalar_fields = |value: GraphReceiptValue<'_>| {
            value.bytes_parts([
                &shell.to_be_bytes(),
                &[u8::from(schema)],
                &(self.covered & !source_bit).to_be_bytes(),
                self.fields[..self.count].as_flattened(),
            ])
        };
        match &self.source_targets {
            None => scalar_fields(value),
            Some((slot, targets)) => value.record(1, |row| {
                row.field(1, scalar_fields)?;
                row.field(2, |value| value.u32(*slot as u32))?;
                row.field(3, |value| targets.write(value))
            }),
        }
    }
}

fn descriptor_error(_: PublishedValueError) -> GraphReceiptError {
    GraphReceiptError::Unsupported("invalid sealed CrateInfo descriptor")
}

impl SealedCrateFields {
    pub(super) fn capture(
        &mut self,
        provider: &ProviderOccurrence,
    ) -> Result<CrateOriginalFrame, GraphReceiptError> {
        let Some(origin) = provider.original_origin() else {
            return Ok(CrateOriginalFrame::default());
        };
        let PublishedNode::Provider(row) = origin.node() else {
            return Err(GraphReceiptError::Unsupported(
                "invalid sealed CrateInfo carrier",
            ));
        };
        // ProviderOccurrence authenticated these exact edges when it acquired
        // its origin. Bind the supplemental mask to that same ordered schema.
        if row.identity.as_ref() != provider.identity()
            || row.has_schema != provider.has_schema()
            || !row.names.iter().eq(provider.fields().keys())
        {
            return Err(GraphReceiptError::Unsupported(
                "invalid sealed CrateInfo carrier",
            ));
        }
        let edges = origin.arena().edges(row.values).map_err(descriptor_error)?;
        if edges.len() != provider.fields().len() || edges.len() > u64::BITS as usize {
            return Err(GraphReceiptError::Unsupported(
                "invalid sealed CrateInfo field count",
            ));
        }
        if self.0.is_none() {
            self.0 = Some(Originals::new()?);
        }
        let originals = self.0.as_mut().expect("original proof bank admitted");
        let mut result = CrateOriginalFrame::default();
        if row.files_to_run.is_none() {
            result.shell = originals.ordinal(origin)?.map(|id| (id, row.has_schema));
        }
        for (slot, (name, edge)) in row.names.iter().zip(edges.iter()).enumerate() {
            if !PENDING_CRATE_FIELDS.contains(&name.as_str()) {
                continue;
            }
            let value = origin.arena().resolve(edge).map_err(descriptor_error)?;
            if name == "compile_data_targets"
                && let Some(targets) = originals.capture_source_targets(&value)?
            {
                result.source_targets = Some((slot, targets));
                result.covered |= 1 << slot;
                continue;
            }
            if let Some(frame) = originals.empty_field(name, &value)? {
                result.fields[result.count] = frame;
                result.count += 1;
                result.covered |= 1 << slot;
            }
        }
        Ok(result)
    }
}

impl Originals {
    fn new() -> Result<Self, GraphReceiptError> {
        let bytes = Depsets::storage_bytes_for_capacity(MAX_DEPSET_OCCURRENCES)
            .zip(FileNodes::storage_bytes_for_capacity(MAX_SOURCE_MEMBERS))
            .and_then(|(depsets, file_nodes)| {
                MAX_SCRATCH
                    .checked_sub(depsets)?
                    .checked_sub(file_nodes)?
                    .checked_sub(MAX_SOURCE_FRAME_BYTES)
            })
            .ok_or(GraphReceiptError::Limit(GraphReceiptLimit::Bytes))?;
        let resolver = SealedOccurrenceResolver::new(MAX_ORIGINALS, MAX_REPLAY_WORK, bytes)
            .map_err(|_| GraphReceiptError::Limit(GraphReceiptLimit::Bytes))?;
        Ok(Self {
            resolver,
            depsets: Depsets::with_capacity(MAX_DEPSET_OCCURRENCES),
            file_nodes: FileNodes::with_capacity(MAX_SOURCE_MEMBERS),
            source_probes: MAX_SOURCE_PROBES,
            source_members: MAX_SOURCE_MEMBERS,
            source_bytes: MAX_SOURCE_ENCODED_BYTES,
        })
    }

    fn ordinal(&mut self, value: &PublishedValueRef) -> Result<Option<u32>, GraphReceiptError> {
        match self.resolver.identify(value) {
            Ok(ordinal) => Ok(ordinal.map(|ordinal| ordinal.ordinal())),
            // Optional proof: an unavailable original leaves its mask bit
            // unchanged. A malformed binding still refuses the receipt.
            Err(PublishedValueError::Limit(_)) => Ok(None),
            Err(error) => Err(descriptor_error(error)),
        }
    }

    fn empty_field(
        &mut self,
        name: &str,
        value: &PublishedValueRef,
    ) -> Result<Option<[u8; 10]>, GraphReceiptError> {
        let mut frame = [0; 10];
        let depset = match (name, value.node()) {
            ("aliases" | "extra_named_deps", PublishedNode::Dictionary(edges))
                if value
                    .arena()
                    .edges(*edges)
                    .map_err(descriptor_error)?
                    .is_empty() =>
            {
                frame[0] = 1;
                None
            }
            ("compile_data_targets" | "deps" | "proc_macro_deps", PublishedNode::Depset(root))
                if root.depth == 0
                    && root.element_type == AnalysisValueType::Empty
                    && value
                        .arena()
                        .depset_inputs(root)
                        .map_err(descriptor_error)?
                        .is_empty() =>
            {
                frame[0] = 2;
                frame[9] = match root.order {
                    DepsetOrder::Default => 1,
                    DepsetOrder::Postorder => 2,
                    DepsetOrder::Preorder => 3,
                    DepsetOrder::Topological => 4,
                };
                Some(&root.occurrence)
            }
            _ => return Ok(None),
        };
        let Some(frozen) = self.ordinal(value)? else {
            return Ok(None);
        };
        frame[1..5].copy_from_slice(&frozen.to_be_bytes());
        if let Some(depset) = depset {
            let Some(occurrence) = self.depset_ordinal(depset) else {
                return Ok(None);
            };
            frame[5..9].copy_from_slice(&occurrence.to_be_bytes());
        }
        Ok(Some(frame))
    }

    fn depset_ordinal(&mut self, key: &AnalysisDepsetOccurrence) -> Option<u32> {
        if let Some(id) = self.depsets.get_index_of(key) {
            return Some(id as u32);
        }
        let id = self.depsets.len();
        if id == MAX_DEPSET_OCCURRENCES {
            return None;
        }
        self.depsets.insert(key.clone(), ());
        Some(id as u32)
    }

    fn capture_source_targets(
        &mut self,
        root: &PublishedValueRef,
    ) -> Result<Option<SourceTargets>, GraphReceiptError> {
        let PublishedNode::Depset(depset) = root.node() else {
            return Ok(None);
        };
        if depset.element_type != AnalysisValueType::ConfiguredTarget {
            return Ok(None);
        }
        let inputs = root
            .arena()
            .depset_inputs(depset)
            .map_err(descriptor_error)?;
        let count = inputs.len();
        if count == 0
            || count > MAX_SOURCE_MEMBERS_PER_FIELD
            || count > self.source_probes
            || count > self.source_members
        {
            return Ok(None);
        }
        self.source_probes -= count;
        let Some(original) = self.ordinal(root)? else {
            return Ok(None);
        };
        let Some(occurrence) = self.depset_ordinal(&depset.occurrence) else {
            return Ok(None);
        };
        let mut members = Vec::new();
        members
            .try_reserve_exact(count)
            .map_err(|_| GraphReceiptError::Limit(GraphReceiptLimit::Bytes))?;
        let mut remaining_bytes = self.source_bytes;
        for input in inputs.iter() {
            if input.is_transitive() {
                return Ok(None);
            }
            let target = root
                .arena()
                .resolve(input.edge())
                .map_err(descriptor_error)?;
            let Some((label, files)) = source_target_parts(&target) else {
                return Ok(None);
            };
            let ([repo, package, name], mapping) = label_components(label);
            let frame_bytes = [repo, package, name, mapping.unwrap_or("")]
                .into_iter()
                .try_fold(96usize, |bytes, part| bytes.checked_add(part.len()));
            let Some(after) = frame_bytes.and_then(|bytes| remaining_bytes.checked_sub(bytes))
            else {
                return Ok(None);
            };
            remaining_bytes = after;
            let Some(original) = self.ordinal(&target)? else {
                return Ok(None);
            };
            let Some(occurrence) = self.depset_ordinal(&files.occurrence()) else {
                return Ok(None);
            };
            let key = files.node_identity();
            let node = match self.file_nodes.get_index_of(&key) {
                Some(id) => id,
                None => {
                    let id = self.file_nodes.len();
                    if id == MAX_SOURCE_MEMBERS {
                        return Ok(None);
                    }
                    self.file_nodes.insert(key, ());
                    id
                }
            };
            let coordinates = [
                original,
                occurrence,
                node as u32,
                order_tag(files.order()),
                files.depth() as u32,
            ];
            members.push(SourceTarget {
                target,
                coordinates,
            });
        }
        self.source_members -= count;
        self.source_bytes = remaining_bytes;
        Ok(Some(SourceTargets {
            coordinates: [
                original,
                occurrence,
                order_tag(depset.order),
                depset.depth as u32,
            ],
            members,
        }))
    }
}

fn order_tag(order: DepsetOrder) -> u32 {
    match order {
        DepsetOrder::Default => 1,
        DepsetOrder::Postorder => 2,
        DepsetOrder::Preorder => 3,
        DepsetOrder::Topological => 4,
    }
}

fn source_target_parts(
    target: &PublishedValueRef,
) -> Option<(
    &slug_identity_v2::CanonicalLabel,
    &slug_build_api_v2::AnalysisDepset,
)> {
    let PublishedNode::FileTarget(target) = target.node() else {
        return None;
    };
    let files = target.compact_source_files()?;
    let leaf = files.singleton_value()?;
    if leaf.original_origin().is_some() {
        return None;
    }
    let AnalysisValueKind::Artifact(AnalysisArtifact::Source(label)) = leaf.kind() else {
        return None;
    };
    Some((label, files))
}

struct SourceTarget {
    target: PublishedValueRef,
    coordinates: [u32; 5],
}

struct SourceTargets {
    coordinates: [u32; 4],
    members: Vec<SourceTarget>,
}

impl SourceTargets {
    fn write(&self, value: GraphReceiptValue<'_>) -> Written {
        value.record(1, |row| {
            let root = self.coordinates.map(u32::to_be_bytes);
            row.field(1, |value| value.bytes(root.as_flattened()))?;
            row.field(2, |value| {
                value.sequence(self.members.len(), |items| {
                    for member in &self.members {
                        let (label, _) = source_target_parts(&member.target)
                            .expect("exact retained source Target");
                        let coordinates = member.coordinates.map(u32::to_be_bytes);
                        items.item(|value| {
                            value.record(1, |row| {
                                row.field(1, |value| value.bytes(coordinates.as_flattened()))?;
                                row.field(2, |value| write_crate_label(value, label))
                            })
                        })?;
                    }
                    Ok(())
                })
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use std::any::Any;
    use std::num::NonZeroUsize;
    use std::sync::Arc;

    use slug_build_api_v2::AnalysisDepset;
    use slug_build_api_v2::AnalysisValue;
    use slug_build_api_v2::published_value::PublishedEdge;
    use slug_build_api_v2::published_value::PublishedOriginalBinding;
    use slug_build_api_v2::published_value::PublishedProvider;
    use slug_build_api_v2::published_value::PublishedRootSlot;
    use slug_build_api_v2::published_value::PublishedValueArena;
    use slug_build_api_v2::published_value::PublishedValueArenaBuilder;
    use slug_query_v2::receipt::GraphReceiptLimits;
    use slug_query_v2::receipt::GraphReceiptVerb;
    use slug_query_v2::receipt::GraphReceiptWriter;

    use super::*;

    #[derive(Debug)]
    struct Anchors<const N: usize>([usize; N]);
    impl<const N: usize> PublishedOriginalBinding for Anchors<N> {
        fn as_any(&self) -> &dyn Any {
            self
        }
        fn root_count(&self) -> usize {
            self.0.len()
        }
        fn imported_arenas(&self) -> &[PublishedValueArena] {
            &[]
        }
        fn anchored_occurrence(&self, slot: PublishedRootSlot) -> Option<NonZeroUsize> {
            NonZeroUsize::new(*self.0.get(slot.index())?)
        }
    }

    #[test]
    fn sealed_compile_data_source_targets_preserve_alias_order_and_refuse_foreign_bodies() {
        use slug_build_api_v2::AnalysisTargetIdentity;
        use slug_build_api_v2::ConfiguredTargetValue;
        use slug_build_api_v2::DefaultInfo;
        use slug_build_api_v2::ProviderCollection;
        use slug_build_api_v2::ProviderValue;
        use slug_build_api_v2::published_value::PublishedDepsetInput;
        use slug_build_api_v2::published_value::SourceFileTarget;
        use slug_identity_v2::CanonicalLabel;

        let project = |anchors, labels: [&str; 2], unsupported: bool, order| {
            let mut builder = PublishedValueArenaBuilder::new();
            let root = builder.reserve().unwrap();
            let left = builder.reserve().unwrap();
            let right = builder.reserve().unwrap();
            let first_label = CanonicalLabel::parse(labels[0]).unwrap();
            let first_default = DefaultInfo::from_source_file_target(first_label.clone(), None);
            let mut values = Vec::new();
            for (index, (id, label)) in [left, right].into_iter().zip(labels).enumerate() {
                let label = CanonicalLabel::parse(label).unwrap();
                let has_default = !unsupported || index == 0;
                let providers = if has_default {
                    let default = if label == first_label {
                        first_default.clone()
                    } else {
                        DefaultInfo::from_source_file_target(label.clone(), None)
                    };
                    vec![ProviderValue::DefaultInfo(default)]
                } else {
                    Vec::new()
                };
                let target = ConfiguredTargetValue::new(
                    AnalysisTargetIdentity::null(label),
                    ProviderCollection::from_values(providers, false).unwrap(),
                );
                let node = if has_default {
                    builder
                        .compact_source_file_target(
                            &SourceFileTarget::from_target(&target).unwrap(),
                            2,
                        )
                        .unwrap()
                } else {
                    PublishedNode::ConfiguredTarget {
                        identity: target.identity().clone(),
                        providers: Arc::from([]),
                    }
                };
                builder.set_node(id, node).unwrap();
                values.push(AnalysisValue::configured_target(target));
            }
            let exact = AnalysisDepset::new(order, values, Vec::new()).unwrap();
            builder
                .set_depset(
                    root,
                    order,
                    exact.element_type(),
                    exact.depth(),
                    exact.occurrence(),
                    &[left, right].map(|id| PublishedDepsetInput::direct(PublishedEdge::Local(id))),
                )
                .unwrap();
            for id in [root, left, right] {
                builder
                    .set_original_slot(id, PublishedRootSlot::new(id.index()).unwrap())
                    .unwrap();
            }
            let arena = builder.seal(Arc::new(Anchors(anchors))).unwrap();
            let evidence = Originals::new()
                .unwrap()
                .capture_source_targets(&arena.value(root).unwrap())
                .unwrap()?;
            let mut writer = GraphReceiptWriter::new(
                GraphReceiptVerb::Cquery,
                "source_targets_test",
                GraphReceiptLimits::new(1, 64, 4096, 12),
            )
            .unwrap();
            writer
                .record(1, |row| row.field(1, |value| evidence.write(value)))
                .unwrap();
            Some(writer.finish().unwrap().sha256)
        };
        let single = "@@//pkg:file";
        let shared = project([7, 8, 8], [single; 2], false, DepsetOrder::Default);
        assert!(shared.is_some());
        assert_eq!(
            shared,
            project([71, 81, 81], [single; 2], false, DepsetOrder::Default)
        );
        assert_ne!(
            shared,
            project([7, 8, 9], [single; 2], false, DepsetOrder::Default)
        );
        assert_ne!(
            shared,
            project([7, 8, 8], [single; 2], false, DepsetOrder::Postorder)
        );
        let targets = [single, "@@//pkg:other"];
        let ordered = project([7, 8, 9], targets, false, DepsetOrder::Default);
        assert_ne!(
            ordered,
            project(
                [7, 8, 9],
                [targets[1], targets[0]],
                false,
                DepsetOrder::Default
            )
        );
        assert!(project([7, 8, 9], targets, true, DepsetOrder::Default).is_none());
        assert!(project([7, 8, 0], targets, false, DepsetOrder::Default).is_none());
    }

    #[test]
    fn sealed_crate_empty_fields_preserve_aliases_and_unproved_masks() {
        let capture = |anchors, order, schema| {
            let mut builder = PublishedValueArenaBuilder::new();
            let provider = builder.reserve().unwrap();
            let alias = builder.reserve().unwrap();
            let named = builder.reserve().unwrap();
            let deps = builder.reserve().unwrap();
            let empty = builder.append_edges(&[]).unwrap();
            for dict in [alias, named] {
                builder
                    .set_node(dict, PublishedNode::Dictionary(empty))
                    .unwrap();
            }
            let projected_deps = AnalysisDepset::empty(order);
            builder
                .set_depset(
                    deps,
                    order,
                    AnalysisValueType::Empty,
                    0,
                    projected_deps.occurrence(),
                    &[],
                )
                .unwrap();
            let edges = builder
                .append_edges(&[
                    PublishedEdge::Local(alias),
                    PublishedEdge::Local(deps),
                    PublishedEdge::Local(named),
                ])
                .unwrap();
            builder
                .set_node(
                    provider,
                    PublishedNode::Provider(PublishedProvider {
                        identity: super::super::rust_crate_info_identity().into(),
                        has_schema: schema,
                        names: ["aliases".into(), "deps".into(), "extra_named_deps".into()].into(),
                        values: edges,
                        files_to_run: None,
                    }),
                )
                .unwrap();
            for node in [provider, alias, named, deps] {
                builder
                    .set_original_slot(node, PublishedRootSlot::new(node.index()).unwrap())
                    .unwrap();
            }
            let arena = builder.seal(Arc::new(Anchors(anchors))).unwrap();
            let original = |value, id| {
                AnalysisValue::with_original_origin(value, arena.value(id).unwrap()).unwrap()
            };
            let empty_dict = || AnalysisValue::dictionary([]).unwrap();
            let projected = arena
                .value(provider)
                .unwrap()
                .project_provider([
                    ("aliases", original(empty_dict(), alias)),
                    (
                        "deps",
                        original(AnalysisValue::depset(projected_deps), deps),
                    ),
                    ("extra_named_deps", original(empty_dict(), named)),
                ])
                .unwrap();
            let evidence = SealedCrateFields::default().capture(&projected).unwrap();
            let mut writer = GraphReceiptWriter::new(
                GraphReceiptVerb::Cquery,
                "sealed_crate_test",
                GraphReceiptLimits::new(1, 3, 1024, 4),
            )
            .unwrap();
            writer
                .record(1, |row| row.field(1, |value| evidence.write(value)))
                .unwrap();
            (evidence.covered(), writer.finish().unwrap().sha256)
        };
        let shared = capture([7, 8, 8, 9], DepsetOrder::Default, true);
        assert_eq!(shared.0, 0b111);
        assert_eq!(
            shared,
            capture([51, 52, 52, 53], DepsetOrder::Default, true)
        );
        assert_ne!(
            shared.1,
            capture([7, 8, 10, 9], DepsetOrder::Default, true).1
        );
        assert_ne!(
            shared.1,
            capture([7, 8, 8, 9], DepsetOrder::Postorder, true).1
        );
        assert_ne!(
            shared.1,
            capture([7, 8, 8, 9], DepsetOrder::Default, false).1
        );
        let unresolved = capture([7, 8, 0, 9], DepsetOrder::Default, true);
        assert_eq!(unresolved.0, 0b011);
    }
}
