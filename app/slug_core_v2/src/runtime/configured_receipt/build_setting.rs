//! The schemaful, published provider from Skylib's common_settings.bzl.

use slug_build_api_v2::AnalysisInteger;
use slug_build_api_v2::AnalysisNumber;
use slug_build_api_v2::AnalysisValue;
use slug_build_api_v2::AnalysisValueKind;
use slug_build_api_v2::ProviderOccurrence;
use slug_build_api_v2::published_value::PublishedNode;
use slug_build_api_v2::published_value::PublishedValueError;
use slug_build_api_v2::published_value::PublishedValueRef;
use slug_build_api_v2::published_value::SealedOccurrenceResolver;
use slug_query_v2::receipt::GraphReceiptError;
use slug_query_v2::receipt::GraphReceiptValue;

use super::Written;

const SOURCE: &str = "@@bazel_skylib+//rules:common_settings.bzl";
const EXPORTED: &str = "BuildSettingInfo";
const MAX_OCCURRENCES: usize = 2_048;
const MAX_RESOLUTION_WORK: usize = 262_144;
const MAX_RESOLUTION_BYTES: usize = 1 << 20;
const MAX_LIST_PROBES: usize = 32_768;

pub(super) struct BuildSettings {
    occurrences: Option<SealedOccurrenceResolver>,
    list_probes: usize,
}

impl Default for BuildSettings {
    fn default() -> Self {
        Self {
            occurrences: None,
            list_probes: MAX_LIST_PROBES,
        }
    }
}

pub(super) struct BuildSettingFrame<'a> {
    occurrence: u32,
    setting: Setting<'a>,
}

#[derive(Clone, Copy)]
enum Setting<'a> {
    Bool(bool),
    Integer(&'a AnalysisInteger),
    String(&'a str),
    StringList(u32, &'a [AnalysisValue]),
}

impl BuildSettings {
    fn ordinal(&mut self, original: &PublishedValueRef) -> Result<Option<u32>, GraphReceiptError> {
        let resolution = (|| {
            if self.occurrences.is_none() {
                self.occurrences = Some(SealedOccurrenceResolver::new(
                    MAX_OCCURRENCES,
                    MAX_RESOLUTION_WORK,
                    MAX_RESOLUTION_BYTES,
                )?);
            }
            self.occurrences.as_mut().unwrap().identify(original)
        })();
        match resolution {
            Ok(ordinal) => Ok(ordinal.map(|ordinal| ordinal.ordinal())),
            Err(PublishedValueError::Limit(_)) => Ok(None),
            Err(_) => Err(GraphReceiptError::Unsupported(
                "invalid BuildSettingInfo occurrence",
            )),
        }
    }

    pub(super) fn capture<'a>(
        &mut self,
        provider: &'a ProviderOccurrence,
    ) -> Result<Option<BuildSettingFrame<'a>>, GraphReceiptError> {
        if !provider
            .identity()
            .user_id()
            .is_some_and(|id| id.source_label() == SOURCE && id.exported_name() == EXPORTED)
            || !provider.has_schema()
            || provider.fields().len() != 1
        {
            return Ok(None);
        }
        let (Some(original), Some(field)) = (provider.original_origin(), provider.field("value"))
        else {
            return Ok(None);
        };
        let PublishedNode::Provider(row) = original.node() else {
            return Err(GraphReceiptError::Unsupported(
                "invalid BuildSettingInfo carrier",
            ));
        };
        // The original attachment authenticates every field edge. Recheck the
        // wrapper's schema marker and exclude any hidden native payload.
        if row.files_to_run.is_some() || !row.has_schema {
            return Ok(None);
        }
        let setting = match field.kind() {
            AnalysisValueKind::Boolean(value) => Setting::Bool(value),
            AnalysisValueKind::Number(AnalysisNumber::Integer(value)) => Setting::Integer(value),
            AnalysisValueKind::String(value) => Setting::String(value),
            AnalysisValueKind::List(items) => {
                let Some(remaining) = self.list_probes.checked_sub(items.len()) else {
                    return Ok(None);
                };
                self.list_probes = remaining;
                if !items.iter().all(|item| item.as_str().is_some()) {
                    return Ok(None);
                }
                let Some(list) = field.original_origin() else {
                    return Ok(None);
                };
                let Some(ordinal) = self.ordinal(list)? else {
                    return Ok(None);
                };
                Setting::StringList(ordinal, items)
            }
            _ => return Ok(None),
        };
        let Some(occurrence) = self.ordinal(original)? else {
            return Ok(None);
        };
        Ok(Some(BuildSettingFrame {
            occurrence,
            setting,
        }))
    }
}

impl BuildSettingFrame<'_> {
    pub(super) fn write(&self, output: GraphReceiptValue<'_>) -> Written {
        output.record(1, |row| {
            row.field(1, |value| value.u32(self.occurrence))?;
            row.field(2, |value| match self.setting {
                Setting::Bool(boolean) => value.boolean(boolean),
                Setting::String(text) => value.text(text),
                Setting::Integer(integer) => value.record(1, |row| {
                    row.field(1, |value| value.boolean(integer.is_negative()))?;
                    row.field(2, |value| value.bytes(integer.magnitude()))
                }),
                Setting::StringList(occurrence, items) => value.record(2, |row| {
                    row.field(1, |value| value.u32(occurrence))?;
                    row.field(2, |value| {
                        value.sequence(items.len(), |entries| {
                            for item in items {
                                entries.item(|value| {
                                    let text =
                                        item.as_str().ok_or(GraphReceiptError::Unsupported(
                                            "invalid checked BuildSettingInfo list member",
                                        ))?;
                                    value.text(text)
                                })?;
                            }
                            Ok(())
                        })
                    })
                }),
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use std::any::Any;
    use std::num::NonZeroUsize;
    use std::sync::Arc;

    use slug_build_api_v2::ProviderId;
    use slug_build_api_v2::ProviderIdentity;
    use slug_build_api_v2::published_value::PublishedEdge;
    use slug_build_api_v2::published_value::PublishedNodeId;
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
    struct Anchors(usize, usize);

    impl PublishedOriginalBinding for Anchors {
        fn as_any(&self) -> &dyn Any {
            self
        }
        fn root_count(&self) -> usize {
            self.1
        }
        fn imported_arenas(&self) -> &[PublishedValueArena] {
            &[]
        }
        fn anchored_occurrence(&self, slot: PublishedRootSlot) -> Option<NonZeroUsize> {
            NonZeroUsize::new(self.0 + slot.index())
        }
    }

    fn row(builder: &mut PublishedValueArenaBuilder, value: &AnalysisValue) -> PublishedNodeId {
        let id = builder.reserve().unwrap();
        let node = match value.kind() {
            AnalysisValueKind::Boolean(value) => builder.boolean_leaf(value).unwrap(),
            AnalysisValueKind::String(value) => builder.string_leaf(value).unwrap(),
            AnalysisValueKind::List(items) => {
                let children = items
                    .iter()
                    .map(|item| PublishedEdge::Local(row(builder, item)))
                    .collect::<Vec<_>>();
                PublishedNode::List(builder.append_edges(&children).unwrap())
            }
            _ => PublishedNode::Native(builder.native_atom(value.clone()).unwrap()),
        };
        builder.set_node(id, node).unwrap();
        builder
            .set_original_slot(id, PublishedRootSlot::new(id.index()).unwrap())
            .unwrap();
        id
    }

    fn published(
        source: &str,
        anchor: usize,
        value: AnalysisValue,
        has_schema: bool,
        extra: bool,
    ) -> ProviderOccurrence {
        let mut builder = PublishedValueArenaBuilder::new();
        let field = row(&mut builder, &value);
        let root = builder.reserve().unwrap();
        let edge = PublishedEdge::Local(field);
        let (names, values) = if extra {
            (vec!["extra", "value"], vec![edge, edge])
        } else {
            (vec!["value"], vec![edge])
        };
        let values = builder.append_edges(&values).unwrap();
        builder
            .set_node(
                root,
                PublishedNode::Provider(PublishedProvider {
                    identity: ProviderIdentity::user(ProviderId::new(source, EXPORTED).unwrap())
                        .into(),
                    has_schema,
                    names: Arc::<[_]>::from(
                        names.iter().map(|name| (*name).into()).collect::<Vec<_>>(),
                    )
                    .into(),
                    values,
                    files_to_run: None,
                }),
            )
            .unwrap();
        builder
            .set_original_slot(root, PublishedRootSlot::new(root.index()).unwrap())
            .unwrap();
        let arena = builder
            .seal(Arc::new(Anchors(anchor, root.index() + 1)))
            .unwrap();
        let value =
            AnalysisValue::with_original_origin(value, arena.value(field).unwrap()).unwrap();
        arena
            .value(root)
            .unwrap()
            .project_provider(names.into_iter().map(|name| (name, value.clone())))
            .unwrap()
    }

    #[test]
    fn published_build_setting_receipt_binds_typed_values_and_order() {
        let list = |items: &[&str]| {
            AnalysisValue::list(
                items
                    .iter()
                    .map(|item| AnalysisValue::string(*item))
                    .collect::<Vec<_>>(),
            )
        };
        // The strings represent delivered values after repeatable normalization.
        let providers = [
            published(SOURCE, 1, AnalysisValue::boolean(true), true, false),
            published(SOURCE, 1, AnalysisValue::integer(1), true, false),
            published(SOURCE, 1, AnalysisValue::integer(-1), true, false),
            published(SOURCE, 1, AnalysisValue::string("1"), true, false),
            published(SOURCE, 1, list(&["a,b", "c", "c"]), true, false),
            published(SOURCE, 1, list(&["c", "a,b", "c"]), true, false),
            published(SOURCE, 1, list(&["a,b", "c"]), true, false),
        ];
        let hash = |uses: &[&ProviderOccurrence]| {
            let mut writer = GraphReceiptWriter::new(
                GraphReceiptVerb::Cquery,
                "build_setting_test",
                GraphReceiptLimits::new(8, 128, 4096, 12),
            )
            .unwrap();
            let mut settings = BuildSettings::default();
            for provider in uses {
                let frame = settings.capture(provider).unwrap().unwrap();
                writer
                    .record(9, |record| record.field(1, |value| frame.write(value)))
                    .unwrap();
            }
            writer.finish().unwrap().sha256
        };
        let mut distinct = std::collections::HashSet::new();
        for provider in &providers {
            assert!(distinct.insert(hash(&[provider])));
        }
        let same_value_new_occurrence =
            published(SOURCE, 50, list(&["a,b", "c", "c"]), true, false);
        assert_eq!(hash(&[&providers[4]]), hash(&[&same_value_new_occurrence]));
        assert_ne!(
            hash(&[&providers[4], &providers[4]]),
            hash(&[&providers[4], &same_value_new_occurrence])
        );
    }

    #[test]
    fn build_setting_receipt_leaves_foreign_and_other_schemas_unprojected() {
        let value = AnalysisValue::boolean(true);
        let mut settings = BuildSettings::default();
        for provider in [
            published("@@//custom:settings.bzl", 1, value.clone(), true, false),
            published(SOURCE, 1, value.clone(), false, false),
            published(SOURCE, 1, value.clone(), true, true),
            published(SOURCE, 1, AnalysisValue::float(1.0), true, false),
            published(
                SOURCE,
                1,
                AnalysisValue::list(vec![value.clone()]),
                true,
                false,
            ),
            ProviderOccurrence::new(
                ProviderIdentity::user(ProviderId::new(SOURCE, EXPORTED).unwrap()),
                [("value", value)],
            )
            .with_schema_classification(true),
        ] {
            assert!(settings.capture(&provider).unwrap().is_none());
        }
    }
}
