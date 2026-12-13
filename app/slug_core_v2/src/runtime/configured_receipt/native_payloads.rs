//! Native provider bodies under the existing selected-provider receipt limits.

use slug_build_api_v2::ProviderValue;
use slug_build_api_v2::TemplateVariableInfo;
use slug_query_v2::receipt::GraphReceiptError;
use slug_query_v2::receipt::GraphReceiptLimit;
use slug_query_v2::receipt::GraphReceiptRecord;
use slug_query_v2::receipt::GraphReceiptValue;
use slug_query_v2::receipt::GraphReceiptWriter;
use starlark_map::small_map::SmallMap;

use super::ArtifactDepsets;
use super::Written;
use super::packed_crate_text_lengths;
use super::write_crate_label;

const MAX_TEMPLATE_OCCURRENCES: usize = 4_096;
const MAX_TEMPLATE_SCRATCH: usize = 128 << 10;
type TemplateOccurrences<'a> = SmallMap<&'a TemplateVariableInfo, ()>;

#[derive(Default)]
pub(super) struct NativePayloads<'a> {
    // Borrowed values pin every exact occurrence through the selection.
    // Only first-encounter ordinals and complete ordered bodies are emitted.
    templates: Option<TemplateOccurrences<'a>>,
    build_settings: super::build_setting::BuildSettings,
}

impl<'a> NativePayloads<'a> {
    pub(super) fn write(
        &mut self,
        writer: &mut GraphReceiptWriter,
        node: u32,
        slot: usize,
        provider: &'a ProviderValue,
    ) -> Result<bool, GraphReceiptError> {
        match provider {
            ProviderValue::ConstraintValueInfo(info) => {
                write_slot(writer, 3, node, slot, |value| {
                    value.record(1, |row| {
                        row.field(1, |value| write_crate_label(value, info.value()))?;
                        row.field(2, |value| write_crate_label(value, info.setting()))?;
                        row.field(3, |value| match info.default_value() {
                            Some(label) => value.present(|value| write_crate_label(value, label)),
                            None => value.absent(),
                        })
                    })
                })?;
            }
            ProviderValue::PlatformInfo(info) => {
                write_slot(writer, 4, node, slot, |value| {
                    value.record(1, |row| {
                        row.field(1, |value| value.text(&info.label))?;
                        row.field(2, |value| {
                            write_pairs(
                                value,
                                info.constraints
                                    .iter()
                                    .map(|(key, val)| (key.as_str(), val.as_str())),
                            )
                        })?;
                        row.field(3, |value| {
                            write_pairs(
                                value,
                                info.exec_properties
                                    .iter()
                                    .map(|(key, val)| (key.as_str(), val.as_str())),
                            )
                        })
                    })
                })?;
            }
            ProviderValue::FeatureFlagInfo(info) => {
                write_slot(writer, 5, node, slot, |value| value.text(info.value()))?;
            }
            ProviderValue::TemplateVariableInfo(info) => {
                return self.write_template(writer, node, slot, info);
            }
            ProviderValue::Occurrence(provider) => {
                let Some(setting) = self.build_settings.capture(provider)? else {
                    return Ok(false);
                };
                write_slot(writer, 9, node, slot, |value| setting.write(value))?;
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn write_template(
        &mut self,
        writer: &mut GraphReceiptWriter,
        node: u32,
        slot: usize,
        info: &'a TemplateVariableInfo,
    ) -> Result<bool, GraphReceiptError> {
        if self.templates.is_none() {
            if TemplateOccurrences::storage_bytes_for_capacity(MAX_TEMPLATE_OCCURRENCES)
                .is_none_or(|bytes| bytes > MAX_TEMPLATE_SCRATCH)
            {
                return Ok(false);
            }
            self.templates = Some(TemplateOccurrences::with_capacity(MAX_TEMPLATE_OCCURRENCES));
        }
        let templates = self.templates.as_mut().expect("admitted template table");
        let previous = templates.get_index_of(&info);
        let id = previous.unwrap_or(templates.len());
        if id == MAX_TEMPLATE_OCCURRENCES {
            return Ok(false);
        }
        write_slot(writer, 6, node, slot, |value| match previous {
            Some(_) => value.u32(id as u32),
            None => value.record(1, |row| {
                row.field(1, |value| value.u32(id as u32))?;
                row.field(2, |value| {
                    write_pairs(
                        value,
                        info.variables()
                            .iter()
                            .map(|(key, val)| (key.as_str(), val.as_str())),
                    )
                })
            }),
        })?;
        if previous.is_none() {
            templates.insert(info, ());
        }
        Ok(true)
    }
}

pub(super) fn write_empty_instrumented_files(
    writer: &mut GraphReceiptWriter,
    node: u32,
    slot: usize,
    provider: &ProviderValue,
    artifact_depsets: &mut ArtifactDepsets,
) -> Result<bool, GraphReceiptError> {
    let ProviderValue::Occurrence(provider) = provider else {
        return Ok(false);
    };
    let Some([instrumented, metadata]) = provider.empty_instrumented_files_roots() else {
        return Ok(false);
    };
    write_slot(writer, 8, node, slot, |value| {
        value.sequence(2, |items| {
            items.item(|value| artifact_depsets.write_root(value, instrumented))?;
            items.item(|value| artifact_depsets.write_root(value, metadata))
        })
    })?;
    Ok(true)
}

pub(super) fn write_slot(
    writer: &mut GraphReceiptWriter,
    tag: u16,
    node: u32,
    slot: usize,
    body: impl FnOnce(GraphReceiptValue<'_>) -> Written,
) -> Result<(), GraphReceiptError> {
    let slot =
        u32::try_from(slot).map_err(|_| GraphReceiptError::Limit(GraphReceiptLimit::Rows))?;
    writer.record(tag, |row| write_slot_fields(row, node, slot, body))
}

pub(super) fn write_slot_fields(
    row: &mut GraphReceiptRecord<'_>,
    node: u32,
    slot: u32,
    body: impl FnOnce(GraphReceiptValue<'_>) -> Written,
) -> Result<(), GraphReceiptError> {
    row.field(1, |value| {
        value.bytes_parts([&node.to_be_bytes(), &slot.to_be_bytes()])
    })?;
    row.field(2, body)
}

fn write_pairs<'a>(
    value: GraphReceiptValue<'_>,
    pairs: impl ExactSizeIterator<Item = (&'a str, &'a str)>,
) -> Written {
    value.sequence(pairs.len(), |items| {
        for (key, value) in pairs {
            let lengths = packed_crate_text_lengths([Some(key), Some(value)])?;
            items.item(|item| {
                item.bytes_parts([lengths.as_flattened(), key.as_bytes(), value.as_bytes()])
            })?;
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use slug_build_api_v2::ConstraintValueInfo;
    use slug_build_api_v2::FeatureFlagInfo;
    use slug_build_api_v2::PackageGroupContents;
    use slug_build_api_v2::PackageSpecificationInfo;
    use slug_build_api_v2::PlatformInfo;
    use slug_identity_v2::ApparentLabel;
    use slug_identity_v2::CanonicalLabel;
    use slug_identity_v2::RepositoryMapping;
    use slug_identity_v2::RepositoryMappingId;
    use slug_query_v2::receipt::GraphReceiptDigest;
    use slug_query_v2::receipt::GraphReceiptLimits;
    use slug_query_v2::receipt::GraphReceiptVerb;

    use super::*;

    fn capture(providers: &[ProviderValue]) -> (GraphReceiptDigest, Vec<bool>) {
        let mut writer = GraphReceiptWriter::new(
            GraphReceiptVerb::Cquery,
            super::super::PROVIDER_IDENTITY_SECTION,
            GraphReceiptLimits::new(32, 256, 4096, 12),
        )
        .unwrap();
        let mut payloads = NativePayloads::default();
        let admitted = providers
            .iter()
            .enumerate()
            .map(|(node, provider)| {
                payloads
                    .write(&mut writer, node as u32, 7, provider)
                    .unwrap()
            })
            .collect();
        (writer.finish().unwrap(), admitted)
    }

    #[test]
    fn empty_instrumented_files_require_exact_builtin_and_default_order_roots() {
        use slug_build_api_v2::AnalysisDepset;
        use slug_build_api_v2::AnalysisValue;
        use slug_build_api_v2::DepsetOrder;
        use slug_build_api_v2::ProviderId;
        use slug_build_api_v2::ProviderIdentity;
        use slug_build_api_v2::ProviderOccurrence;

        let builtin = ProviderIdentity::builtin("InstrumentedFilesInfo");
        let lookalike = ProviderIdentity::user(
            ProviderId::new("@@//coverage:shim.bzl", "InstrumentedFilesInfo").unwrap(),
        );
        let coverage = |identity, metadata_order| {
            ProviderValue::Occurrence(ProviderOccurrence::new(
                identity,
                [
                    (
                        "instrumented_files",
                        AnalysisValue::depset(AnalysisDepset::empty(DepsetOrder::Default)),
                    ),
                    (
                        "metadata_files",
                        AnalysisValue::depset(AnalysisDepset::empty(metadata_order)),
                    ),
                ],
            ))
        };
        let mut writer = GraphReceiptWriter::new(
            GraphReceiptVerb::Cquery,
            super::super::PROVIDER_IDENTITY_SECTION,
            GraphReceiptLimits::new(4, 32, 256, 6),
        )
        .unwrap();
        let mut artifact_depsets = ArtifactDepsets::new().unwrap();
        for provider in [
            coverage(lookalike, DepsetOrder::Default),
            coverage(builtin.clone(), DepsetOrder::Postorder),
            ProviderValue::Occurrence(ProviderOccurrence::empty(builtin.clone())),
        ] {
            assert!(
                !write_empty_instrumented_files(
                    &mut writer,
                    0,
                    2,
                    &provider,
                    &mut artifact_depsets,
                )
                .unwrap()
            );
        }
        let provider = coverage(builtin, DepsetOrder::Default);
        assert!(
            write_empty_instrumented_files(&mut writer, 0, 2, &provider, &mut artifact_depsets,)
                .unwrap()
        );
        assert_eq!(writer.finish().unwrap().rows, 1);
    }

    #[test]
    fn native_constraint_platform_and_flag_bind_complete_publication_values() {
        let setting = CanonicalLabel::parse("@@//platform:setting").unwrap();
        let constraint = |mapping: &str, with_default: bool| {
            let mapping = RepositoryMapping::new(RepositoryMappingId::new(mapping).unwrap());
            let value = ApparentLabel::parse("//platform:value")
                .unwrap()
                .resolve(&mapping);
            let default = CanonicalLabel::parse("@@//platform:default").unwrap();
            ProviderValue::ConstraintValueInfo(ConstraintValueInfo::new(
                value,
                setting.clone(),
                with_default.then(|| Arc::new(default)),
            ))
        };
        let flag = |text: &str| ProviderValue::FeatureFlagInfo(FeatureFlagInfo::new(text));
        let platform = |name: &str, property: bool| {
            let mut result = PlatformInfo::new(name);
            let values = if property {
                &mut result.exec_properties
            } else {
                &mut result.constraints
            };
            values.insert("same".into(), "text".into());
            ProviderValue::PlatformInfo(result)
        };
        let receipt = |value| {
            let (digest, admitted) = capture(&[value]);
            assert_eq!(admitted, [true]);
            digest.sha256
        };
        assert_eq!(receipt(flag("enabled")), receipt(flag("enabled")));
        assert_ne!(receipt(flag("enabled")), receipt(flag("disabled")));
        assert_ne!(
            receipt(constraint("left", true)),
            receipt(constraint("right", true))
        );
        assert_ne!(
            receipt(constraint("left", true)),
            receipt(constraint("left", false))
        );
        assert_ne!(
            receipt(platform("linux", false)),
            receipt(platform("linux", true))
        );
        assert_ne!(
            receipt(platform("linux", true)),
            receipt(platform("other", true))
        );
    }

    #[test]
    fn native_templates_preserve_order_and_shared_occurrences() {
        let template = |entries: [(&str, &str); 2]| {
            ProviderValue::TemplateVariableInfo(TemplateVariableInfo::new(
                entries
                    .into_iter()
                    .map(|(key, value)| {
                        (
                            compact_str::CompactString::new(key),
                            compact_str::CompactString::new(value),
                        )
                    })
                    .collect(),
            ))
        };
        let entries = [("a", "b"), ("c", "d")];
        let first = template(entries);
        let fresh = template(entries);
        let (shared, admitted) = capture(&[first.clone(), first.clone()]);
        assert_eq!(admitted, [true, true]);
        assert_eq!(shared, capture(&[fresh.clone(), fresh.clone()]).0);
        assert_ne!(shared.sha256, capture(&[first.clone(), fresh]).0.sha256);
        assert_ne!(
            capture(&[first]).0.sha256,
            capture(&[template([entries[1], entries[0]])]).0.sha256,
        );

        let unknown = ProviderValue::PackageSpecificationInfo(
            PackageSpecificationInfo::new(Arc::new(PackageGroupContents::default()), []).unwrap(),
        );
        let (receipt, admitted) = capture(&[unknown]);
        assert_eq!(admitted, [false]);
        assert_eq!(receipt.rows, 0);
    }
}
