//! Ordered body projection for a sealed callable graph.

use compact_str::CompactString;

use crate::CallableGlobalAccess;
use crate::CallableParameterMode;
use crate::CallableSourceAuthority;
use crate::analysis_value::owner_witness::WitnessBudget;
use crate::analysis_value::owner_witness::WitnessError;
use crate::analysis_value::owner_witness::WitnessWriter;

use super::FunctionEvaluationOwner;
use super::FunctionOwnerDomain;
use super::FunctionSymbolName;
use super::PublishedCode;
use super::PublishedEdge;
use super::PublishedEdgeRange;
use super::PublishedNode;
use super::PublishedParameter;
use super::PublishedParameterRequirement;
use super::PublishedValueRef;

type Result<T = ()> = std::result::Result<T, WitnessError>;
type ChildOrdinal<'a> = dyn FnMut(&PublishedValueRef, &mut WitnessBudget) -> Result<u32> + 'a;

/// Write one complete admitted callable or associated value body, in publication
/// equality order. `owner_witness` and `source_witness` must authenticate the
/// borrowed Loading owners. The caller supplies the shared, guarded child
/// ordinals and proves every reachable body and alternate descriptor before
/// committing this witness. No arena coordinates enter the wire.
#[doc(hidden)]
pub(super) fn write_bzl_callable_definition(
    writer: &mut WitnessWriter<'_>,
    original: &PublishedValueRef,
    owner_witness: impl FnOnce(&FunctionEvaluationOwner, &mut WitnessBudget) -> Result<[u8; 32]>,
    source_witness: impl FnOnce(&CallableSourceAuthority, &mut WitnessBudget) -> Result<[u8; 32]>,
    ordinal: &mut dyn FnMut(&PublishedValueRef, &mut WitnessBudget) -> Result<u32>,
) -> Result {
    write_callable_definition(
        writer, original, FunctionOwnerDomain::BzlLoad, owner_witness, source_witness, ordinal,
    )
}

/// Write an exact local configured-rule Def using the same sealed descriptor
/// codec. The supplied authorities and child ordinals are independently paid.
#[doc(hidden)]
pub fn write_configured_callable_definition(
    writer: &mut WitnessWriter<'_>,
    original: &PublishedValueRef,
    owner_witness: impl FnOnce(&FunctionEvaluationOwner, &mut WitnessBudget) -> Result<[u8; 32]>,
    source_witness: impl FnOnce(&CallableSourceAuthority, &mut WitnessBudget) -> Result<[u8; 32]>,
    ordinal: &mut dyn FnMut(&PublishedValueRef, &mut WitnessBudget) -> Result<u32>,
) -> Result {
    let PublishedNode::Function(function) = original.node() else {
        return Err(WitnessError::Unsupported);
    };
    if original.original_slot().is_none()
        || !matches!(function.symbol.name(), FunctionSymbolName::Local(_))
    {
        return Err(WitnessError::Unsupported);
    }
    write_callable_definition(
        writer, original, FunctionOwnerDomain::ConfiguredRule, owner_witness, source_witness, ordinal,
    )
}

fn write_callable_definition(
    writer: &mut WitnessWriter<'_>,
    original: &PublishedValueRef,
    domain: FunctionOwnerDomain,
    owner_witness: impl FnOnce(&FunctionEvaluationOwner, &mut WitnessBudget) -> Result<[u8; 32]>,
    source_witness: impl FnOnce(&CallableSourceAuthority, &mut WitnessBudget) -> Result<[u8; 32]>,
    ordinal: &mut dyn FnMut(&PublishedValueRef, &mut WitnessBudget) -> Result<u32>,
) -> Result {
    writer.budget().charge(1, 0)?;
    let mut edges = Edges { original, ordinal };
    match original.node() {
        PublishedNode::Function(function) => {
            if function.symbol.owner().domain() != domain {
                return Err(WitnessError::Unsupported);
            }
            writer.tag(24)?;
            writer.child(|budget| owner_witness(function.symbol.owner(), budget))?;
            match function.symbol.name() {
                FunctionSymbolName::Local(ordinal) => {
                    writer.tag(0)?;
                    writer.bytes(&ordinal.to_be_bytes())?;
                }
                FunctionSymbolName::Exported(name) => {
                    writer.tag(1)?;
                    writer.text(name)?;
                }
            }
            edges.code(writer, &function.code, source_witness)?;
            edges.parameters(writer, &function.parameters)?;
            edges.optional(writer, function.return_annotation)?;
            writer.count(function.capture_names.len())?;
            for name in &*function.capture_names {
                writer.text(name)?;
            }
            if original
                .arena()
                .edges(function.captures)
                .map_err(|_| WitnessError::Invalid)?
                .len()
                != function.capture_names.len()
            {
                return Err(WitnessError::Invalid);
            }
            edges.range(writer, function.captures)
        }
        PublishedNode::Intrinsic(intrinsic) => {
            writer.tag(25)?;
            writer.text(intrinsic.api.canonical())?;
            writer.count(intrinsic.api.version() as usize)?;
            edges.parameters(writer, &intrinsic.parameters)?;
            edges.optional(writer, intrinsic.return_annotation)?;
            edges.optional(writer, intrinsic.receiver)
        }
        PublishedNode::Code(code) => {
            writer.tag(26)?;
            edges.code(writer, code, source_witness)
        }
        PublishedNode::Struct { names, values } => {
            if original
                .arena()
                .edges(*values)
                .map_err(|_| WitnessError::Invalid)?
                .len()
                != names.len()
            {
                return Err(WitnessError::Invalid);
            }
            write_struct_fields(writer, names)?;
            edges.range(writer, *values)
        }
        PublishedNode::Cell { contents } => {
            writer.tag(28)?;
            edges.optional(writer, *contents)
        }
        PublishedNode::Tuple(values) => {
            writer.tag(29)?;
            edges.range(writer, *values)
        }
        _ => Err(WitnessError::Unsupported),
    }
}

/// Write the ordered field header of a checked sealed Struct descriptor.
pub(super) fn write_struct_fields(writer: &mut WitnessWriter<'_>, names: &[CompactString]) -> Result {
    writer.tag(27)?;
    writer.count(names.len())?;
    for name in names {
        writer.text(name)?;
    }
    Ok(())
}

struct Edges<'a, 'b> {
    original: &'a PublishedValueRef,
    ordinal: &'a mut ChildOrdinal<'b>,
}

impl Edges<'_, '_> {
    fn one(&mut self, writer: &mut WitnessWriter<'_>, edge: PublishedEdge) -> Result {
        writer.budget().charge(1, 0)?;
        let child = self
            .original
            .arena()
            .resolve(edge)
            .map_err(|_| WitnessError::Invalid)?;
        let ordinal = (self.ordinal)(&child, writer.budget())?;
        writer.count(ordinal as usize)
    }

    fn optional(&mut self, writer: &mut WitnessWriter<'_>, edge: Option<PublishedEdge>) -> Result {
        writer.tag(u8::from(edge.is_some()))?;
        if let Some(edge) = edge {
            self.one(writer, edge)?;
        }
        Ok(())
    }

    fn range(&mut self, writer: &mut WitnessWriter<'_>, range: PublishedEdgeRange) -> Result {
        let original = self.original;
        let edges = original
            .arena()
            .edges(range)
            .map_err(|_| WitnessError::Invalid)?;
        writer.count(edges.len())?;
        for edge in edges.iter() {
            self.one(writer, edge)?;
        }
        Ok(())
    }

    fn code(
        &mut self,
        writer: &mut WitnessWriter<'_>,
        code: &PublishedCode,
        source_witness: impl FnOnce(&CallableSourceAuthority, &mut WitnessBudget) -> Result<[u8; 32]>,
    ) -> Result {
        writer.child(|budget| source_witness(&code.source, budget))?;
        writer.text(&code.name)?;
        writer.count(code.definition.start as usize)?;
        writer.count(code.definition.end as usize)?;
        self.range(writer, code.dependencies)?;
        writer.count(code.globals.len())?;
        for global in &*code.globals {
            writer.text(&global.name)?;
            writer.tag(match global.access {
                CallableGlobalAccess::Read => 0,
                CallableGlobalAccess::Write => 1,
                CallableGlobalAccess::ReadWrite => 2,
            })?;
            self.optional(writer, global.value)?;
        }
        Ok(())
    }

    fn parameters(
        &mut self,
        writer: &mut WitnessWriter<'_>,
        params: &[PublishedParameter],
    ) -> Result {
        writer.count(params.len())?;
        for parameter in params {
            writer.text(&parameter.name)?;
            writer.tag(match parameter.mode {
                CallableParameterMode::PositionalOnly => 0,
                CallableParameterMode::PositionalOrNamed => 1,
                CallableParameterMode::NamedOnly => 2,
                CallableParameterMode::Args => 3,
                CallableParameterMode::Kwargs => 4,
            })?;
            self.optional(writer, parameter.annotation)?;
            match parameter.requirement {
                PublishedParameterRequirement::Required => writer.tag(0)?,
                PublishedParameterRequirement::Optional => writer.tag(1)?,
                PublishedParameterRequirement::Defaulted(edge) => {
                    writer.tag(2)?;
                    self.one(writer, edge)?;
                }
                PublishedParameterRequirement::Variadic => writer.tag(3)?,
            }
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "callable_witness_tests.rs"]
mod tests;
