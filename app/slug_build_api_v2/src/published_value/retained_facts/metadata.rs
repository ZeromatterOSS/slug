use super::*;

fn parameters(
    parameters: &[PublishedParameter],
    draft: &Draft<'_>,
    meter: &mut Meter<'_>,
) -> Result<(), PublishedValueError> {
    for parameter in parameters {
        meter.record()?; // Complete name, mode, requirement and presence flags.
        if let PublishedParameterRequirement::Defaulted(edge) = parameter.requirement {
            draft.edge(edge, meter)?;
        }
        draft.optional_edge(parameter.annotation, meter)?;
    }
    Ok(())
}
fn code(
    code: &PublishedCode,
    draft: &Draft<'_>,
    sources: &mut sources::LocalSources,
    meter: &mut Meter<'_>,
) -> Result<(), PublishedValueError> {
    meter.record()?; // Name, definition span, source guard and range descriptor.
    draft.range(code.dependencies, meter)?;
    sources.observe(&code.source, meter)?;
    for global in &*code.globals {
        meter.record()?; // Complete name/access and value-presence record.
        draft.optional_edge(global.value, meter)?;
    }
    Ok(())
}
fn target_identity(
    identity: &crate::AnalysisTargetIdentity,
    meter: &mut Meter<'_>,
) -> Result<(), PublishedValueError> {
    for _ in 0..target_identity_facts(identity) {
        meter.record()?;
    }
    Ok(())
}

pub(super) fn target_identity_facts(identity: &crate::AnalysisTargetIdentity) -> usize {
    // A complete label, plus any configuration and execution-platform label.
    1 + usize::from(identity.alias_label().is_some())
        + identity.configured().map_or(0, |key| {
            1 + usize::from(key.toolchain_execution_platform().is_some())
        })
}

pub(super) fn constructor_names(schema: &PublishedProviderSchema) -> &[compact_str::CompactString] {
    match schema {
        PublishedProviderSchema::Schemaless => &[],
        PublishedProviderSchema::List(names)
        | PublishedProviderSchema::Documented(names)
        | PublishedProviderSchema::Initialized(names) => names,
    }
}

pub(super) fn row<B: checked_backing::Backing>(
    row: &PublishedNode,
    draft: &Draft<'_>,
    sources: &mut sources::LocalSources,
    meter: &mut Meter<'_>,
) -> Result<(), PublishedValueError> {
    match row {
        PublishedNode::Function(function) => {
            meter.record()?; // Symbol Local ordinal or complete Global name.
            meter.record()?; // Declared owner reference (payload remains in owner DAG).
            code(&function.code, draft, sources, meter)?;
            parameters(&function.parameters, draft, meter)?;
            draft.optional_edge(function.return_annotation, meter)?;
            draft.range(function.captures, meter)?;
            meter.count_records(&function.capture_names)?;
        }
        PublishedNode::Intrinsic(intrinsic) => {
            meter.record()?; // Complete canonical API ID and version.
            parameters(&intrinsic.parameters, draft, meter)?;
            draft.optional_edge(intrinsic.return_annotation, meter)?;
            draft.optional_edge(intrinsic.receiver, meter)?;
        }
        PublishedNode::Code(value) => code(value, draft, sources, meter)?,
        PublishedNode::ProviderConstructor(constructor) => {
            meter.record()?; // Complete ProviderId source label/export name.
            meter.count_records(constructor_names(&constructor.schema))?;
            draft.optional_edge(constructor.init, meter)?;
        }
        PublishedNode::RawProviderConstructor { provider, .. } => draft.edge(*provider, meter)?,
        PublishedNode::Cell { contents } => draft.optional_edge(*contents, meter)?,
        PublishedNode::Set(range)
        | PublishedNode::List(range)
        | PublishedNode::Tuple(range)
        | PublishedNode::Dictionary(range) => draft.range(*range, meter)?,
        PublishedNode::Struct { names, values } => {
            draft.range(*values, meter)?;
            meter.count_records(names)?;
        }
        PublishedNode::Provider(provider) => {
            if provider.identity.body_facts() != 0 {
                meter.record()?;
            }
            draft.range(provider.values, meter)?;
            if !provider.has_fixed_names() {
                meter.count_records(&provider.names.backing)?;
                if provider.names.has_selection() {
                    meter.record()?;
                }
            }
            if let Some(value) = &provider.files_to_run {
                meter.native(value.retained_visits())?;
            }
        }
        PublishedNode::ConfiguredTarget {
            identity,
            providers,
        } => {
            target_identity(identity, meter)?;
            for provider in &**providers {
                meter.record()?;
                match provider {
                    PublishedTargetProvider::Occurrence(edge) => draft.edge(*edge, meter)?,
                    PublishedTargetProvider::FileDefault(default) => {
                        draft.edge(default.view(), meter)?
                    }
                    PublishedTargetProvider::Native { provider, view } => {
                        draft.edge(*view, meter)?;
                        meter.native(provider.retained_visits())?;
                    }
                }
            }
        }
        PublishedNode::FileTarget(target) => {
            if let Some(identity) = &target.identity {
                target_identity(identity, meter)?;
            }
            match &target.default {
                FileTargetDefault::View(default) => draft.edge(default.view(), meter)?,
                FileTargetDefault::Source(files) => {
                    meter.record()?; // Canonical DefaultInfo header.
                    meter.native(files.retained_visits())?;
                }
            }
        }
        PublishedNode::Depset(depset) => {
            for input in depset.successors.resolve(draft.depset_inputs)?.iter() {
                meter.work()?;
                draft.check_edge(input.edge())?;
            }
            meter.add(depset.successors.record_count())?;
        }
        PublishedNode::CcVariables(variables) => {
            draft.optional_edge(variables.parent, meter)?;
            B::paired_edges(draft, &variables.locals, |(_, edge)| *edge, meter)?;
            for (_, seed) in &*variables.seed {
                meter.record()?;
                match seed {
                    PublishedVariableSeed::Value(edge) => draft.edge(*edge, meter)?,
                    PublishedVariableSeed::Sequence(range) => draft.range(*range, meter)?,
                    PublishedVariableSeed::Missing => {}
                    PublishedVariableSeed::Error(_) => meter.record()?,
                }
            }
        }
        PublishedNode::Native(native) => meter.native(native.retained_visits())?,
        PublishedNode::Leaf(_) => {}
        PublishedNode::SourceArtifact(file) => {
            meter.add(file.body_facts())?;
            meter.native += file.body_facts();
        }
    }
    Ok(())
}
