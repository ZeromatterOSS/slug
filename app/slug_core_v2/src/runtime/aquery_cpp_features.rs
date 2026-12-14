//! Retained C++ feature configurations in declaration order.

use slug_build_api_v2::cc_features::CcActionConfig;
use slug_build_api_v2::cc_features::CcEnvSet;
use slug_build_api_v2::cc_features::CcExecOs;
use slug_build_api_v2::cc_features::CcExpandable;
use slug_build_api_v2::cc_features::CcFeature;
use slug_build_api_v2::cc_features::CcFeatureConfiguration;
use slug_build_api_v2::cc_features::CcFlagGroup;
use slug_build_api_v2::cc_features::CcFlagSet;
use slug_build_api_v2::cc_features::CcStringChunk;
use slug_build_api_v2::cc_features::CcTool;
use slug_build_api_v2::cc_features::CcToolPathOrigin;
use slug_build_api_v2::cc_features::CcToolchainFeatureModel;
use slug_build_api_v2::cc_features::CcWithFeatureSet;
use slug_query_v2::receipt::GraphReceiptError;
use slug_query_v2::receipt::GraphReceiptLimit;
use slug_query_v2::receipt::GraphReceiptRecord;
use slug_query_v2::receipt::GraphReceiptValue;
use slug_query_v2::receipt::WrittenGraphValue;
use starlark_map::small_map::SmallMap;

use super::super::aquery_file_action_fields::write_field_artifact;
use super::texts;

type Written = Result<WrittenGraphValue, GraphReceiptError>;

/// The borrowing evaluation pins every exact occurrence. Model backing
/// identity is immaterial: its contents are structurally compared by Analysis.
pub(super) struct FeatureConfigurations<'a> {
    occurrences: SmallMap<&'a CcFeatureConfiguration, ()>,
    limit: usize,
}

impl<'a> FeatureConfigurations<'a> {
    pub(super) fn new(limit: usize) -> Result<Self, GraphReceiptError> {
        SmallMap::<&CcFeatureConfiguration, ()>::storage_bytes_for_capacity(limit)
            .filter(|&bytes| bytes <= 1 << 20)
            .ok_or(GraphReceiptError::Limit(GraphReceiptLimit::Bytes))?;
        Ok(Self {
            occurrences: SmallMap::with_capacity(limit),
            limit,
        })
    }

    pub(super) fn write(
        &mut self,
        value: GraphReceiptValue<'_>,
        configuration: &'a CcFeatureConfiguration,
    ) -> Written {
        if let Some(id) = self.occurrences.get_index_of(&configuration) {
            return value.record(1, |row| row.field(1, |value| value.u32(id as u32)));
        }
        let id = self.occurrences.len();
        if id == self.limit {
            return Err(GraphReceiptError::Limit(GraphReceiptLimit::Rows));
        }
        self.occurrences.insert(configuration, ());
        let configured = configuration.model();
        let model = &configured.model;
        value.record(2, |row| {
            row.field(1, |value| value.u32(id as u32))?;
            row.field(2, |value| {
                texts(value, configured.requested.iter().map(|s| s.as_str()))
            })?;
            row.field(3, |value| {
                texts(
                    value,
                    configured.enabled_features.iter().map(|s| s.as_str()),
                )
            })?;
            row.field(4, |value| {
                texts(
                    value,
                    configured.enabled_action_configs.iter().map(|s| s.as_str()),
                )
            })?;
            write_toolchain_model(row, 5, model)
        })
    }
}

/// The model's full ordered body. Callers account for actual native
/// occurrences independently of sharing its immutable model allocation.
pub(super) fn write_toolchain_model(
    row: &mut GraphReceiptRecord<'_>,
    first: u16,
    model: &CcToolchainFeatureModel,
) -> Result<(), GraphReceiptError> {
    row.field(first, |value| value.text(&model.tools_directory))?;
    row.field(first + 1, |value| value.u32(os(model.exec_os)))?;
    row.field(first + 2, |value| {
        texts(
            value,
            model
                .default_features_and_action_configs
                .iter()
                .map(|s| s.as_str()),
        )
    })?;
    row.field(first + 3, |value| {
        ordered(value, model.artifact_name_patterns.iter(), |value, pattern| {
            value.record(1, |row| {
                row.field(1, |value| value.text(&pattern.category))?;
                row.field(2, |value| value.text(&pattern.prefix))?;
                row.field(3, |value| value.text(&pattern.extension))
            })
        })
    })?;
    row.field(first + 4, |value| ordered(value, model.features.iter(), feature))?;
    row.field(first + 5, |value| ordered(value, model.action_configs.iter(), action))
}

fn os(os: CcExecOs) -> u32 {
    match os {
        CcExecOs::Linux => 1,
        CcExecOs::Darwin => 2,
        CcExecOs::Freebsd => 3,
        CcExecOs::Openbsd => 4,
    }
}

fn ordered<T>(
    value: GraphReceiptValue<'_>,
    items: impl ExactSizeIterator<Item = T>,
    mut write: impl FnMut(GraphReceiptValue<'_>, T) -> Written,
) -> Written {
    value.sequence(items.len(), |sequence| {
        for item in items {
            sequence.item(|value| write(value, item))?;
        }
        Ok(())
    })
}

fn optional_text(value: GraphReceiptValue<'_>, text: Option<&str>) -> Written {
    match text {
        Some(text) => value.present(|value| value.text(text)),
        None => value.absent(),
    }
}

fn feature(value: GraphReceiptValue<'_>, feature: &CcFeature) -> Written {
    // Implied and required names can form legitimate cycles. Their retained
    // edges are strings; following the names would lose their exact order.
    value.record(1, |row| {
        row.field(1, |value| value.text(&feature.name))?;
        row.field(2, |value| value.boolean(feature.enabled))?;
        row.field(3, |value| {
            ordered(value, feature.flag_sets.iter(), flag_set)
        })?;
        row.field(4, |value| ordered(value, feature.env_sets.iter(), env_set))?;
        row.field(5, |value| {
            ordered(value, feature.requires.iter(), |value, required| {
                texts(value, required.iter().map(|s| s.as_str()))
            })
        })?;
        row.field(6, |value| {
            texts(value, feature.implies.iter().map(|s| s.as_str()))
        })?;
        row.field(7, |value| {
            texts(value, feature.provides.iter().map(|s| s.as_str()))
        })
    })
}

fn action(value: GraphReceiptValue<'_>, action: &CcActionConfig) -> Written {
    value.record(1, |row| {
        row.field(1, |value| value.text(&action.action_name))?;
        row.field(2, |value| value.boolean(action.enabled))?;
        row.field(3, |value| ordered(value, action.tools.iter(), tool))?;
        row.field(4, |value| ordered(value, action.flag_sets.iter(), flag_set))?;
        row.field(5, |value| {
            texts(value, action.implies.iter().map(|s| s.as_str()))
        })
    })
}

fn tool(value: GraphReceiptValue<'_>, tool: &CcTool) -> Written {
    value.record(1, |row| {
        row.field(1, |value| value.text(tool.path()))?;
        row.field(2, |value| {
            value.u32(match tool.origin() {
                CcToolPathOrigin::FilesystemRoot => 1,
                CcToolPathOrigin::CrosstoolPackage => 2,
                CcToolPathOrigin::WorkspaceRoot => 3,
            })
        })?;
        row.field(3, |value| match tool.artifact() {
            Some(artifact) => value.present(|value| write_field_artifact(value, artifact)),
            None => value.absent(),
        })?;
        row.field(4, |value| {
            ordered(value, tool.with_features.iter(), with_features)
        })?;
        row.field(5, |value| {
            texts(
                value,
                tool.execution_requirements.iter().map(|s| s.as_str()),
            )
        })?;
        row.field(6, |value| value.u32(os(tool.exec_os())))
    })
}

fn with_features(value: GraphReceiptValue<'_>, predicate: &CcWithFeatureSet) -> Written {
    value.record(1, |row| {
        row.field(1, |value| {
            texts(value, predicate.features.iter().map(|s| s.as_str()))
        })?;
        row.field(2, |value| {
            texts(value, predicate.not_features.iter().map(|s| s.as_str()))
        })
    })
}

fn flag_set(value: GraphReceiptValue<'_>, set: &CcFlagSet) -> Written {
    value.record(1, |row| {
        row.field(1, |value| {
            texts(value, set.actions.iter().map(|s| s.as_str()))
        })?;
        row.field(2, |value| {
            ordered(value, set.with_features.iter(), with_features)
        })?;
        row.field(3, |value| {
            ordered(value, set.flag_groups.iter(), |value, group| {
                flag_group(value, group, 1)
            })
        })
    })
}

fn flag_group(value: GraphReceiptValue<'_>, group: &CcFlagGroup, tag: u16) -> Written {
    // Nested groups own their children by value. GraphReceiptWriter checks
    // depth before entering each recursive record, then visits and byte bounds.
    value.record(tag, |row| {
        row.field(1, |value| {
            ordered(
                value,
                group.expandables.iter(),
                |value, expandable| match expandable {
                    CcExpandable::Flag(flag) => value.record(1, |row| {
                        row.field(1, |value| ordered(value, flag.iter(), chunk))
                    }),
                    CcExpandable::Group(group) => flag_group(value, group, 2),
                },
            )
        })?;
        row.field(2, |value| {
            optional_text(value, group.iterate_over.as_deref())
        })?;
        row.field(3, |value| {
            optional_text(value, group.expand_if_available.as_deref())
        })?;
        row.field(4, |value| {
            optional_text(value, group.expand_if_not_available.as_deref())
        })?;
        row.field(5, |value| {
            optional_text(value, group.expand_if_true.as_deref())
        })?;
        row.field(6, |value| {
            optional_text(value, group.expand_if_false.as_deref())
        })?;
        row.field(7, |value| match &group.expand_if_equal {
            Some(equal) => value.present(|value| {
                value.record(1, |row| {
                    row.field(1, |value| value.text(&equal.name))?;
                    row.field(2, |value| value.text(&equal.value))
                })
            }),
            None => value.absent(),
        })
    })
}

fn env_set(value: GraphReceiptValue<'_>, set: &CcEnvSet) -> Written {
    value.record(1, |row| {
        row.field(1, |value| {
            texts(value, set.actions.iter().map(|s| s.as_str()))
        })?;
        row.field(2, |value| {
            ordered(value, set.env_entries.iter(), |value, entry| {
                value.record(1, |row| {
                    row.field(1, |value| value.text(&entry.key))?;
                    row.field(2, |value| ordered(value, entry.value.iter(), chunk))?;
                    row.field(3, |value| {
                        optional_text(value, entry.expand_if_available.as_deref())
                    })
                })
            })
        })?;
        row.field(3, |value| {
            ordered(value, set.with_features.iter(), with_features)
        })
    })
}

fn chunk(value: GraphReceiptValue<'_>, chunk: &CcStringChunk) -> Written {
    let (tag, text) = match chunk {
        CcStringChunk::Literal(text) => (1, text),
        CcStringChunk::Variable(text) => (2, text),
        CcStringChunk::RelativePath(text) => (3, text),
    };
    value.record(tag, |row| row.field(1, |value| value.text(text)))
}

#[test]
fn cpp_feature_receipt_preserves_order_occurrences_and_per_tool_os() {
    use slug_build_api_v2::cc_features::CcToolchainFeatures;
    use slug_query_v2::receipt::GraphReceiptLimits;
    use slug_query_v2::receipt::GraphReceiptVerb;
    use slug_query_v2::receipt::GraphReceiptWriter;

    let configuration = |request: [&str; 2], tool_os| {
        let tool = CcTool::new(
            Some("clang"),
            None,
            Default::default(),
            Default::default(),
            tool_os,
        )
        .unwrap();
        CcToolchainFeatures::new(
            Vec::new(),
            vec![CcActionConfig {
                action_name: "c-compile".into(),
                enabled: true,
                tools: Box::new([tool]),
                flag_sets: Box::new([]),
                implies: Box::new([]),
            }],
            Vec::new(),
            "tools",
            CcExecOs::Linux,
        )
        .unwrap()
        .configure_features(request.into_iter().map(Into::into).collect())
        .unwrap()
    };
    let digest = |uses: [&CcFeatureConfiguration; 2]| {
        let mut features = FeatureConfigurations::new(uses.len()).unwrap();
        let mut writer = GraphReceiptWriter::new(
            GraphReceiptVerb::Aquery,
            "aquery_declarations",
            GraphReceiptLimits::new(2, 512, 4096, 16),
        )
        .unwrap();
        for configuration in uses {
            writer
                .record(1, |row| {
                    row.field(10, |value| features.write(value, configuration))
                })
                .unwrap();
        }
        writer.finish().unwrap().sha256
    };
    let base = configuration(["c-compile", "unselected"], CcExecOs::Linux);
    let fresh = configuration(["c-compile", "unselected"], CcExecOs::Linux);
    let reordered = configuration(["unselected", "c-compile"], CcExecOs::Linux);
    let original = digest([&base, &base]);
    assert_eq!(original, digest([&base, &base.clone()]));
    assert_eq!(original, digest([&fresh, &fresh]));
    assert_ne!(original, digest([&base, &fresh]));
    assert_ne!(original, digest([&reordered, &reordered]));
    let per_tool_os = [
        CcExecOs::Linux,
        CcExecOs::Darwin,
        CcExecOs::Freebsd,
        CcExecOs::Openbsd,
    ]
    .map(|os| {
        let value = configuration(["c-compile", "unselected"], os);
        digest([&value, &value])
    });
    assert_eq!(per_tool_os[0], original);
    for (index, receipt) in per_tool_os.iter().enumerate() {
        assert!(!per_tool_os[..index].contains(receipt));
    }
}
