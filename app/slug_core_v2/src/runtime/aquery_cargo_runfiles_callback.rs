//! Closed retained callback for the pinned Cargo runfiles manifest.

use slug_build_api_v2::AnalysisNumber;
use slug_build_api_v2::AnalysisValueKind;
use slug_build_api_v2::CallableDefinitionSpan;
use slug_build_api_v2::CallableGlobalAccess;
use slug_build_api_v2::CallableParameterMode;
use slug_build_api_v2::analysis_value::owner_witness::WitnessBudget;
use slug_build_api_v2::analysis_value::owner_witness::WitnessError;
use slug_build_api_v2::analysis_value::owner_witness::WitnessWriter;
use slug_build_api_v2::published_value::FunctionOwnerDomain;
use slug_build_api_v2::published_value::FunctionSymbolName;
use slug_build_api_v2::published_value::PublishedFunction;
use slug_build_api_v2::published_value::PublishedIntrinsic;
use slug_build_api_v2::published_value::PublishedNode;
use slug_build_api_v2::published_value::PublishedParameterRequirement;
use slug_build_api_v2::published_value::PublishedScalar;
use slug_build_api_v2::published_value::PublishedValueRef;
use slug_loading_v2::function_owner::configured_callable_source_witness;
use slug_loading_v2::function_owner::write_configured_bzl_owner;

use super::BoundCargoExecutable;
use super::pinned_mapper_header;
use super::pinned_source;

const SHAPE: WitnessError = WitnessError::Unsupported;
const INVALID: WitnessError = WitnessError::Invalid;
const MAX_COMPILED_EDGES: usize = 16;

pub(super) fn write(
    witness: &mut WitnessWriter<'_>,
    root: &PublishedValueRef,
    executable: &BoundCargoExecutable<'_>,
    #[cfg(test)] phase: &mut &'static str,
) -> Result<(), WitnessError> {
    #[cfg(test)]
    {
        *phase = "cargo_callback_mapper_header";
    }
    witness.budget().charge(4, 0)?;
    if !pinned_mapper_header(root) {
        return Err(SHAPE);
    }
    let function = required_function(root, &["file"])?;
    let FunctionSymbolName::Local(ordinal) = function.symbol.name() else {
        return Err(SHAPE);
    };
    witness.bytes(&ordinal.to_be_bytes())?;
    #[cfg(test)]
    {
        *phase = "cargo_callback_mapper_source";
    }
    witness.child(|budget| configured_callable_source_witness(&function.code.source, budget))?;
    #[cfg(test)]
    {
        *phase = "cargo_callback_mapper_captures";
    }
    let captures = root.arena().edges(function.captures).map_err(|_| INVALID)?;
    if captures.len() != 2 || function.capture_names.len() != 2 {
        return Err(SHAPE);
    }
    let mut seen = 0;
    for (name, edge) in function.capture_names.iter().zip(captures.iter()) {
        #[cfg(test)]
        {
            *phase = match name.as_str() {
                "fake_exe" => "cargo_callback_fake_exe_capture",
                "workspace_name" => "cargo_callback_workspace_capture",
                _ => "cargo_callback_mapper_captures",
            };
        }
        witness.budget().charge(2, 0)?;
        let cell = root.arena().resolve(edge).map_err(|_| INVALID)?;
        let PublishedNode::Cell {
            contents: Some(edge),
        } = cell.node()
        else {
            return Err(SHAPE);
        };
        let capture = cell.arena().resolve(*edge).map_err(|_| INVALID)?;
        match name.as_str() {
            "fake_exe" if seen & 1 == 0 => {
                let PublishedNode::Native(file) = capture.node() else {
                    return Err(SHAPE);
                };
                if !matches!(file.value().kind(), AnalysisValueKind::Artifact(file) if executable.matches_file(file))
                {
                    return Err(SHAPE);
                }
                witness.tag(1)?;
                executable.write(witness)?;
                seen |= 1;
            }
            "workspace_name" if seen & 2 == 0 && string(&capture) == Some("_main") => {
                witness.tag(2)?;
                witness.text("_main")?;
                seen |= 2;
            }
            _ => return Err(SHAPE),
        }
    }
    #[cfg(test)]
    {
        *phase = "cargo_callback_mapper_globals";
    }
    let mut helper = match function.code.globals.as_ref() {
        [] => None,
        [read] if read.name == "_rlocationpath" && read.access == CallableGlobalAccess::Read => {
            Some(
                root.arena()
                    .resolve(read.value.ok_or(SHAPE)?)
                    .map_err(|_| INVALID)?,
            )
        }
        _ => return Err(SHAPE),
    };
    witness.tag(u8::from(helper.is_some()))?;
    #[cfg(test)]
    {
        *phase = "cargo_callback_mapper_dependencies";
    }
    compiled(witness, root, function, Some(&mut helper))?;
    #[cfg(test)]
    {
        *phase = "cargo_callback_helper_header";
    }
    let helper = helper.ok_or(SHAPE)?;
    let target = required_function(&helper, &["file", "workspace_name"])?;
    if target.symbol.owner().domain() != FunctionOwnerDomain::BzlLoad
        || target.code.name != "_rlocationpath"
        || target.code.definition
            != (CallableDefinitionSpan {
                start: 11_004,
                end: 11_039,
            })
        || !pinned_source(&target.code.source)
        || !target.capture_names.is_empty()
        || !helper
            .arena()
            .edges(target.captures)
            .map_err(|_| INVALID)?
            .is_empty()
        || !target.code.globals.is_empty()
    {
        return Err(SHAPE);
    }
    #[cfg(test)]
    {
        *phase = "cargo_callback_helper_source";
    }
    witness.child(|budget| configured_callable_source_witness(&target.code.source, budget))?;
    #[cfg(test)]
    {
        *phase = "cargo_callback_helper_owner";
    }
    let owner = write_configured_bzl_owner(witness, target.symbol.owner());
    #[cfg(test)]
    if let Err(error) = owner {
        *phase = match error {
            WitnessError::Limit => "cargo_callback_helper_owner_limit",
            WitnessError::Unsupported => "cargo_callback_helper_owner_unsupported",
            WitnessError::Invalid => "cargo_callback_helper_owner_invalid",
        };
    }
    owner?;
    #[cfg(test)]
    {
        *phase = "cargo_callback_helper_symbol_limit";
    }
    match target.symbol.name() {
        FunctionSymbolName::Local(ordinal) => {
            witness.tag(0)?;
            witness.bytes(&ordinal.to_be_bytes())?;
        }
        FunctionSymbolName::Exported(name) if name.as_ref() == "_rlocationpath" => {
            witness.tag(1)?
        }
        _ => {
            #[cfg(test)]
            {
                *phase = "cargo_callback_helper_symbol_kind";
            }
            return Err(SHAPE);
        }
    }
    #[cfg(test)]
    {
        *phase = "cargo_callback_helper_dependencies";
    }
    compiled(witness, &helper, target, None)
}

fn required_function<'a>(
    root: &'a PublishedValueRef,
    parameters: &[&str],
) -> Result<&'a PublishedFunction, WitnessError> {
    let PublishedNode::Function(function) = root.node() else {
        return Err(SHAPE);
    };
    if root.original_slot().is_none()
        || function.return_annotation.is_some()
        || function.parameters.len() != parameters.len()
        || !function
            .parameters
            .iter()
            .zip(parameters)
            .all(|(parameter, &name)| {
                parameter.name == name
                    && parameter.mode == CallableParameterMode::PositionalOrNamed
                    && parameter.requirement == PublishedParameterRequirement::Required
                    && parameter.annotation.is_none()
            })
    {
        return Err(SHAPE);
    }
    Ok(function)
}

fn compiled(
    witness: &mut WitnessWriter<'_>,
    root: &PublishedValueRef,
    function: &PublishedFunction,
    mut helper: Option<&mut Option<PublishedValueRef>>,
) -> Result<(), WitnessError> {
    let edges = root
        .arena()
        .edges(function.code.dependencies)
        .map_err(|_| INVALID)?;
    if edges.len() > MAX_COMPILED_EDGES {
        return Err(WitnessError::Limit);
    }
    witness.count(edges.len())?;
    for edge in edges.iter() {
        witness.budget().charge(1, 0)?;
        let value = root.arena().resolve(edge).map_err(|_| INVALID)?;
        if let Some(text) = string(&value) {
            witness.tag(0)?;
            witness.text(text)?;
            continue;
        }
        match value.node() {
            PublishedNode::Leaf(leaf) if matches!(leaf.scalar(), Some(PublishedScalar::None)) => {
                witness.tag(1)?;
            }
            PublishedNode::Native(atom)
                if matches!(atom.value().kind(),
                AnalysisValueKind::Number(AnalysisNumber::Integer(n))
                    if !n.is_negative() && n.magnitude() == [3]) =>
            {
                witness.tag(2)?;
            }
            PublishedNode::Intrinsic(method) => {
                pinned_format_signature(method, witness.budget())?;
                let receiver = value
                    .arena()
                    .resolve(method.receiver.ok_or(SHAPE)?)
                    .map_err(|_| INVALID)?;
                let format = string(&receiver)
                    .filter(|text| matches!(*text, "{}={}" | "{}/{}"))
                    .ok_or(SHAPE)?;
                witness.tag(3)?;
                witness.text(format)?;
            }
            PublishedNode::Function(_) => {
                let helper = helper.as_deref_mut().ok_or(SHAPE)?;
                if let Some(before) = helper {
                    if !before.same_original(&value) {
                        return Err(SHAPE);
                    }
                } else {
                    *helper = Some(value);
                }
                // All named and compiled helper references must select the
                // exact same sealed descriptor, including inlined references.
                witness.tag(4)?;
            }
            _ => return Err(SHAPE),
        }
    }
    Ok(())
}

fn pinned_format_signature(
    method: &PublishedIntrinsic,
    budget: &mut WitnessBudget,
) -> Result<(), WitnessError> {
    if method.api.version() != 1
        || method.api.canonical() != "starlark.string.format"
        || method.return_annotation.is_some()
    {
        return Err(SHAPE);
    }
    let [args, kwargs] = method.parameters.as_ref() else {
        return Err(SHAPE);
    };
    // Engine certifies the wrapper and publishes its actual ParametersSpec
    // separately. Bind the exact signature derived for string.format's
    // &Arguments before using the fixed format codec.
    budget.charge(2, 0)?;
    for (parameter, name, mode) in [
        (args, "*args", CallableParameterMode::Args),
        (kwargs, "**kwargs", CallableParameterMode::Kwargs),
    ] {
        if parameter.name != name
            || parameter.mode != mode
            || parameter.requirement != PublishedParameterRequirement::Variadic
            || parameter.annotation.is_some()
        {
            return Err(SHAPE);
        }
    }
    Ok(())
}

fn string(value: &PublishedValueRef) -> Option<&str> {
    match value.node() {
        PublishedNode::Leaf(leaf) => match leaf.scalar()? {
            PublishedScalar::String(text) => Some(text),
            _ => None,
        },
        PublishedNode::Native(value) => match value.value().kind() {
            AnalysisValueKind::String(text) => Some(text),
            _ => None,
        },
        _ => None,
    }
}

#[test]
fn cargo_format_intrinsic_requires_exact_variadic_signature() {
    use std::sync::Arc;

    use slug_build_api_v2::NativeCallableApiId;
    use slug_build_api_v2::published_value::PublishedEdge;
    use slug_build_api_v2::published_value::PublishedNodeId;
    use slug_build_api_v2::published_value::PublishedParameter;

    let receiver = PublishedEdge::Local(PublishedNodeId::new(0).unwrap());
    let parameter = |name: &str, mode| PublishedParameter {
        name: name.into(),
        mode,
        requirement: PublishedParameterRequirement::Variadic,
        annotation: None,
    };
    let exact = PublishedIntrinsic {
        api: NativeCallableApiId::new("starlark.string.format", 1).unwrap(),
        parameters: [
            parameter("*args", CallableParameterMode::Args),
            parameter("**kwargs", CallableParameterMode::Kwargs),
        ]
        .into(),
        return_annotation: None,
        receiver: Some(receiver),
    };
    let mut exact_budget = WitnessBudget::new(2, 0);
    assert_eq!(pinned_format_signature(&exact, &mut exact_budget), Ok(()));
    assert_eq!(exact_budget.remaining(), (0, 0));
    assert_eq!(
        pinned_format_signature(&exact, &mut WitnessBudget::new(1, 0)),
        Err(WitnessError::Limit),
    );

    let mut changed_default = exact.clone();
    Arc::make_mut(&mut changed_default.parameters)[0].requirement =
        PublishedParameterRequirement::Defaulted(receiver);
    let mut changed_order = exact.clone();
    Arc::make_mut(&mut changed_order.parameters).swap(0, 1);
    for changed in [changed_default, changed_order] {
        let mut budget = WitnessBudget::new(2, 0);
        assert_eq!(pinned_format_signature(&changed, &mut budget), Err(SHAPE));
        assert_eq!(budget.remaining(), (0, 0));
    }
}
