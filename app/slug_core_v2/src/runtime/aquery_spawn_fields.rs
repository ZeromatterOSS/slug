//! Typed Spawn fields borrowed from the ordinary Aquery rendering pass.

use slug_build_api_v2::RetainedCommandLineSegment;
use slug_build_api_v2::RetainedParamFileFormat;
use slug_build_api_v2::SpawnSpec;
use slug_build_api_v2::actions::ForcedParamPlacement;
use slug_query_v2::receipt::GraphReceiptError;
use slug_query_v2::receipt::GraphReceiptValue;
use slug_query_v2::receipt::GraphReceiptWriter;
use slug_query_v2::receipt::WrittenGraphValue;

#[derive(Debug, Default, Clone, Copy, Eq, PartialEq)]
pub(super) struct SpawnFieldOmissions {
    /// The optional query observation did not have capacity for offsets.
    pub args_segment_boundaries: bool,
    /// At least one Args snapshot needs the supplemental authored receipt.
    pub has_authored_args: bool,
    /// A declared policy lacks a proof of its local virtual input recipe.
    pub parameter_materialization: bool,
    pub conditional_threshold: bool,
    pub inherited_values: bool,
    pub resource_set_value: bool,
    pub unused_inputs_artifact: bool,
}

/// `ordinal` is the matching declaration ordinal before family/mnemonic filtering.
/// `all_arguments` comes from the caller's normal `SpawnSpec` Aquery expansion.
pub(super) fn write_spawn_fields(
    writer: &mut GraphReceiptWriter,
    ordinal: u32,
    spawn: &SpawnSpec,
    all_arguments: &[String],
    segment_ends: Option<&[usize]>,
    min_param_file_size: Option<i32>,
    resource_witness: Option<&[u8; 32]>,
    placement: impl FnOnce() -> Option<ForcedParamPlacement>,
) -> Result<SpawnFieldOmissions, GraphReceiptError> {
    let environment = spawn.environment();
    let segments = spawn.command_line().segments();
    let mut omissions = SpawnFieldOmissions {
        args_segment_boundaries: segment_ends.is_none(),
        inherited_values: environment.inherited().iter().len() != 0,
        resource_set_value: spawn.resource_set().is_some() && resource_witness.is_none(),
        unused_inputs_artifact: spawn.unused_inputs_list().is_some(),
        ..SpawnFieldOmissions::default()
    };
    writer.record(1, |row| {
        if all_arguments.is_empty() {
            return Err(GraphReceiptError::Unsupported(
                "missing rendered Spawn argv",
            ));
        }
        row.field(1, |value| value.u32(ordinal))?;
        row.field(2, |value| {
            texts(value, all_arguments.iter().map(String::as_str))
        })?;
        row.field(3, |value| pairs(value, environment.declared_fixed()))?;
        row.field(4, |value| pairs(value, environment.fixed().iter()))?;
        row.field(5, |value| texts(value, environment.inherited().iter()))?;
        row.field(6, |value| {
            pairs(value, spawn.execution_requirements().iter())
        })?;
        row.field(7, |value| {
            value.sequence(segments.len(), |sequence| {
                for (index, segment) in segments.iter().enumerate() {
                    let argv_span = segment_ends.and_then(|ends| {
                        all_arguments.get(*ends.get(index)?..*ends.get(index + 1)?)
                    });
                    sequence.item(|value| {
                        encode_segment(
                            value,
                            segment,
                            argv_span,
                            min_param_file_size,
                            &mut omissions,
                        )
                    })?;
                }
                Ok(())
            })
        })?;
        row.field(8, |value| match resource_witness {
            Some(witness) => value.bytes(witness),
            None => value.boolean(omissions.resource_set_value),
        })?;
        row.field(9, |value| value.boolean(omissions.unused_inputs_artifact))?;
        row.field(10, |value| {
            let Some(ends) = segment_ends else {
                return value.absent();
            };
            if ends.len() != segments.len() + 1
                || ends.first() == Some(&0)
                || ends.last() != Some(&all_arguments.len())
                || ends.windows(2).any(|pair| pair[0] > pair[1])
            {
                return Err(GraphReceiptError::Unsupported(
                    "invalid Spawn segment offsets",
                ));
            }
            value.present(|value| {
                value.sequence(ends.len(), |items| {
                    for &end in ends {
                        let end = u32::try_from(end).map_err(|_| {
                            GraphReceiptError::Limit(
                                slug_query_v2::receipt::GraphReceiptLimit::Rows,
                            )
                        })?;
                        items.item(|value| value.u32(end))?;
                    }
                    Ok(())
                })
            })
        })?;
        if omissions.parameter_materialization
            && let Some(spill) = placement()
        {
            // Slot zero of the ordered declaration fixes the primary path.
            // Fields 2, 7 and 10 fix the ordered words, policy and span.
            row.field(11, |value| {
                value.bytes_parts([
                    &spill.segment.to_be_bytes(),
                    &spill.argument.to_be_bytes(),
                    &spill.lines.to_be_bytes(),
                    &spill.bytes.to_be_bytes(),
                    &spill.positional_words.to_be_bytes(),
                ])
            })?;
            omissions.parameter_materialization = false;
        }
        Ok(())
    })?;
    Ok(omissions)
}

fn encode_segment(
    value: GraphReceiptValue<'_>,
    segment: &RetainedCommandLineSegment,
    argv_span: Option<&[String]>,
    min_param_file_size: Option<i32>,
    omissions: &mut SpawnFieldOmissions,
) -> Result<WrittenGraphValue, GraphReceiptError> {
    match segment {
        RetainedCommandLineSegment::LiteralRun(words)
            if argv_span.is_some_and(|span| {
                words.len() == span.len()
                    && words
                        .iter()
                        .map(|word| word.as_str())
                        .eq(span.iter().map(String::as_str))
            }) =>
        {
            // Field 2 already defines these bytes, and field 10 fixes this
            // segment's exact contiguous range in the unspilled argv.
            value.record(3, |_| Ok(()))
        }
        RetainedCommandLineSegment::LiteralRun(words) => value.record(1, |row| {
            row.field(1, |value| {
                texts(value, words.iter().map(|word| word.as_str()))
            })
        }),
        RetainedCommandLineSegment::ArgsSnapshot(snapshot) => {
            omissions.has_authored_args = true;
            value.record(2, |row| {
                row.field(1, |value| {
                    value.u32(match snapshot.recipe().write_format() {
                        RetainedParamFileFormat::Shell => 1,
                        RetainedParamFileFormat::Multiline => 2,
                        RetainedParamFileFormat::FlagPerLine => 3,
                        RetainedParamFileFormat::Gcc => 4,
                    })
                })?;
                row.field(2, |value| {
                    let Some(policy) = snapshot.param_file() else {
                        return value.absent();
                    };
                    omissions.parameter_materialization = true;
                    omissions.conditional_threshold |=
                        !policy.use_always() && min_param_file_size.is_none();
                    value.present(|value| {
                        value.record(1, |row| {
                            row.field(1, |value| value.text(policy.flag_format()))?;
                            row.field(2, |value| value.boolean(policy.use_always()))?;
                            row.field(3, |value| {
                                match min_param_file_size.filter(|_| !policy.use_always()) {
                                    // This schema field is a signed 32-bit big-endian threshold.
                                    Some(bytes) => {
                                        value.present(|value| value.bytes(&bytes.to_be_bytes()))
                                    }
                                    None => value.absent(),
                                }
                            })
                        })
                    })
                })
            })
        }
    }
}

pub(super) fn texts<'a>(
    value: GraphReceiptValue<'_>,
    values: impl ExactSizeIterator<Item = &'a str>,
) -> Result<WrittenGraphValue, GraphReceiptError> {
    value.sequence(values.len(), |sequence| {
        for text in values {
            sequence.item(|value| value.text(text))?;
        }
        Ok(())
    })
}

pub(super) fn pairs<'a>(
    value: GraphReceiptValue<'_>,
    values: impl ExactSizeIterator<Item = (&'a str, &'a str)>,
) -> Result<WrittenGraphValue, GraphReceiptError> {
    value.sequence(values.len(), |sequence| {
        for (name, value) in values {
            sequence.item(|field| {
                field.record(1, |row| {
                    row.field(1, |field| field.text(name))?;
                    row.field(2, |field| field.text(value))
                })
            })?;
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use slug_build_api_v2::ArtifactInputs;
    use slug_build_api_v2::RetainedArgsRecipe;
    use slug_build_api_v2::RetainedCommandLine;
    use slug_build_api_v2::RetainedSpawnArgsSnapshot;
    use slug_build_api_v2::RetainedSpawnInvocation;
    use slug_build_api_v2::RetainedSpawnParamFilePolicy;
    use slug_configuration_v2::CanonicalStringMap;
    use slug_configuration_v2::CanonicalStringSet;
    use slug_configuration_v2::RetainedActionEnvironment;
    use slug_query_v2::receipt::GraphReceiptDigest;
    use slug_query_v2::receipt::GraphReceiptLimits;
    use slug_query_v2::receipt::GraphReceiptVerb;

    use super::*;

    fn spawn(
        verbatim_env: [(&str, &str); 2],
        format: RetainedParamFileFormat,
        use_always: bool,
    ) -> SpawnSpec {
        spawn_segments(
            verbatim_env,
            vec![RetainedCommandLineSegment::ArgsSnapshot(
                RetainedSpawnArgsSnapshot::new(
                    RetainedArgsRecipe::new(Vec::new(), format),
                    Some(RetainedSpawnParamFilePolicy::new("@%s", use_always)),
                ),
            )],
        )
    }

    fn spawn_segments(
        verbatim_env: [(&str, &str); 2],
        segments: Vec<RetainedCommandLineSegment>,
    ) -> SpawnSpec {
        let defaults = RetainedActionEnvironment::from_channels(
            CanonicalStringMap::default(),
            CanonicalStringSet::from_values(["HOME"]),
        );
        SpawnSpec::new(
            RetainedSpawnInvocation::Shell {
                shell_executable: "/bin/bash".into(),
                command: "printf '%s' a b".into(),
                pad_dollar_zero: false,
            },
            RetainedCommandLine::new(segments),
            ArtifactInputs::new(Vec::new()),
            ArtifactInputs::new(Vec::new()),
            Vec::new(),
            None,
            defaults.for_action(true, verbatim_env),
            CanonicalStringMap::from_pairs([("supports-path-mapping", "")]),
            "Probe",
            None::<&str>,
        )
    }

    fn receipt(
        spawn: &SpawnSpec,
        argv: &[String],
        ends: Option<&[usize]>,
    ) -> (GraphReceiptDigest, SpawnFieldOmissions) {
        let mut writer = GraphReceiptWriter::new(
            GraphReceiptVerb::Aquery,
            "spawn_fields",
            GraphReceiptLimits::new(1, 128, 2048, 16),
        )
        .unwrap();
        let omitted =
            write_spawn_fields(&mut writer, 9, spawn, argv, ends, Some(1024), None, || None).unwrap();
        (writer.finish().unwrap(), omitted)
    }

    #[test]
    fn receipt_distinguishes_declared_env_order_argv_and_parameter_policy() {
        let env = [("A", "a"), ("B", "b")];
        let first = spawn(env, RetainedParamFileFormat::Multiline, false);
        let argv = first.render_argv().unwrap();
        let (digest, omitted) = receipt(&first, &argv, None);
        assert!(omitted.args_segment_boundaries);
        assert!(omitted.parameter_materialization);
        assert!(omitted.inherited_values);
        assert!(!omitted.conditional_threshold);
        let mut reordered_argv = argv.clone();
        reordered_argv.swap(1, 2);
        assert_ne!(
            digest.sha256,
            receipt(&first, &reordered_argv, None).0.sha256
        );
        for other in [
            spawn([env[1], env[0]], RetainedParamFileFormat::Multiline, false),
            spawn(env, RetainedParamFileFormat::Shell, false),
            spawn(env, RetainedParamFileFormat::Multiline, true),
        ] {
            assert_eq!(other.environment().fixed(), first.environment().fixed());
            assert_eq!(other.render_argv().unwrap(), argv);
            assert_ne!(digest.sha256, receipt(&other, &argv, None).0.sha256);
        }
    }

    #[test]
    fn literal_segments_reuse_only_their_exact_argv_span() {
        use slug_build_api_v2::NoopArgsDirectoryContext;

        let env = [("A", "a"), ("B", "b")];
        let spawn = spawn_segments(
            env,
            vec![RetainedCommandLineSegment::LiteralRun(
                ["one".into(), "two".into(), "".into()].into(),
            )],
        );
        let mut ends = Vec::new();
        let argv = spawn
            .render_argv_with_context_and_segment_ends(&NoopArgsDirectoryContext, |end| {
                ends.push(end);
            })
            .unwrap();
        assert_eq!(ends, [3, 6]);
        let compact = receipt(&spawn, &argv, Some(&ends)).0;

        // Same byte length, but the actual words disagree with the authored
        // literal run. That run still has its complete, independently encoded body.
        let mut mismatched = argv;
        mismatched[4] = "TWO".into();
        let literal = receipt(&spawn, &mismatched, Some(&ends)).0;
        assert_eq!(
            literal.encoded_bytes - compact.encoded_bytes,
            12 + 3 * 9 + 6
        );
        assert_eq!(literal.visits - compact.visits, 2 + 3);
        assert_ne!(literal.sha256, compact.sha256);

        // Without its offsets the literal is encoded fully, even if the
        // flattened argv contains the same consecutive words.
        let no_span = receipt(&spawn, &spawn.render_argv().unwrap(), None);
        assert!(no_span.1.args_segment_boundaries);
        assert_ne!(no_span.0.sha256, compact.sha256);
    }

    #[test]
    fn segment_offsets_distinguish_equal_argv_and_keep_empty_segments() {
        use slug_build_api_v2::NoopArgsDirectoryContext;
        use slug_build_api_v2::RetainedArgCall;
        use slug_build_api_v2::RetainedScalarArg;
        use slug_build_api_v2::RetainedScalarValue;

        let args = |words: &[&str]| {
            let calls = words
                .iter()
                .map(|word| {
                    RetainedArgCall::Scalar(RetainedScalarArg::new(
                        None::<&str>,
                        RetainedScalarValue::String((*word).into()),
                        None::<&str>,
                    ))
                })
                .collect::<Vec<_>>();
            RetainedCommandLineSegment::ArgsSnapshot(RetainedSpawnArgsSnapshot::new(
                RetainedArgsRecipe::new(calls, RetainedParamFileFormat::Multiline),
                None,
            ))
        };
        let env = [("A", "a"), ("B", "b")];
        let empty = spawn_segments(env, vec![args(&[]), args(&["one", "two"])]);
        let split = spawn_segments(env, vec![args(&["one"]), args(&["two"])]);
        let capture = |spawn: &SpawnSpec| {
            let mut ends = Vec::new();
            let argv = spawn
                .render_argv_with_context_and_segment_ends(&NoopArgsDirectoryContext, |end| {
                    ends.push(end)
                })
                .unwrap();
            assert_eq!(argv, spawn.render_argv().unwrap());
            (argv, ends)
        };
        let (argv, empty_ends) = capture(&empty);
        let (split_argv, split_ends) = capture(&split);
        assert_eq!(argv, split_argv);
        assert_eq!(&argv[..3], ["/bin/bash", "-c", "printf '%s' a b"]);
        assert_eq!(empty_ends, [3, 3, 5]);
        assert_eq!(split_ends, [3, 4, 5]);
        assert_eq!(
            receipt(&empty, &argv, None).0,
            receipt(&split, &argv, None).0
        );
        let (empty_receipt, omissions) = receipt(&empty, &argv, Some(&empty_ends));
        assert_ne!(empty_receipt, receipt(&split, &argv, Some(&split_ends)).0);
        assert!(!omissions.args_segment_boundaries);
        assert!(omissions.has_authored_args);
    }
}
