//! A bounded witness of a supported, closed retained Spawn callback.

use slug_build_api_v2::AnalysisNumber;
use slug_build_api_v2::AnalysisValueKind;
use slug_build_api_v2::CallableGlobalAccess;
use slug_build_api_v2::CallableParameterMode;
use slug_build_api_v2::actions::RetainedSpawnResourceSet;
use slug_build_api_v2::published_value::FunctionSymbolName;
use slug_build_api_v2::published_value::PublishedNode;
use slug_build_api_v2::published_value::PublishedParameter;
use slug_build_api_v2::published_value::PublishedParameterRequirement;
use slug_build_api_v2::published_value::PublishedScalar;
use slug_build_api_v2::published_value::PublishedValueIdentity;
use slug_build_api_v2::published_value::PublishedValueRef;
use slug_build_api_v2::published_value::SealedOccurrenceResolver;
use slug_loading_v2::function_owner::BzlWitnessBudget;
use slug_loading_v2::function_owner::BzlWitnessError;
use slug_loading_v2::function_owner::portable_bzl_owner_witness;
use slug_loading_v2::function_owner::portable_bzl_source_witness;
use slug_query_v2::receipt::GraphReceiptError;
use slug_query_v2::receipt::GraphReceiptLimits;
use slug_query_v2::receipt::GraphReceiptValue;
use slug_query_v2::receipt::GraphReceiptVerb;
use slug_query_v2::receipt::GraphReceiptWriter;
use slug_query_v2::receipt::WrittenGraphValue;
use starlark_map::small_map::SmallMap;

const MAX_OCCURRENCES: usize = 512;
const MAX_RESOLUTION_BYTES: usize = 1 << 20;
const MAX_RESOLUTION_WORK: usize = 131_072;
const SYNTHETIC_SCRATCH: usize = 64 << 10;
const UNSUPPORTED: GraphReceiptError = GraphReceiptError::Unsupported("resource callback graph");
type Written = Result<WrittenGraphValue, GraphReceiptError>;

pub(super) struct ResourceSetWitnesses {
    work: BzlWitnessBudget,
    aliases: Option<Aliases>,
}

impl Default for ResourceSetWitnesses {
    fn default() -> Self {
        Self {
            work: BzlWitnessBudget::new(32_768, 8 << 20),
            aliases: None,
        }
    }
}

type SyntheticAliases = SmallMap<PublishedValueIdentity, ()>;

struct Aliases {
    frozen: SealedOccurrenceResolver,
    synthetic: SyntheticAliases,
}

impl Aliases {
    fn new() -> Option<Self> {
        SyntheticAliases::storage_bytes_for_capacity(MAX_OCCURRENCES)
            .filter(|&bytes| bytes <= SYNTHETIC_SCRATCH)?;
        Some(Self {
            frozen: SealedOccurrenceResolver::new(
                MAX_OCCURRENCES,
                MAX_RESOLUTION_WORK,
                MAX_RESOLUTION_BYTES,
            )
            .ok()?,
            synthetic: SyntheticAliases::with_capacity(MAX_OCCURRENCES),
        })
    }

    fn ordinal(&mut self, value: &PublishedValueRef) -> Result<u32, GraphReceiptError> {
        if value.original_slot().is_some() {
            return self
                .frozen
                .identify(value)
                .map_err(|_| UNSUPPORTED)?
                .map(|id| id.ordinal())
                .ok_or(UNSUPPORTED);
        }
        let key = value.identity();
        let id = match self.synthetic.get_index_of(&key) {
            Some(id) => id,
            None => {
                let id = self.synthetic.len();
                if id == MAX_OCCURRENCES {
                    return Err(UNSUPPORTED);
                }
                self.synthetic.insert(key, ());
                id
            }
        };
        Ok((1 << 31) | id as u32)
    }
}

fn owner_error(error: BzlWitnessError) -> &'static str {
    match error {
        BzlWitnessError::Limit => "resource_set_owner_limit",
        BzlWitnessError::UnsupportedOrigin => "resource_set_unportable_source",
        BzlWitnessError::InvalidOwner => "resource_set_owner",
    }
}

impl ResourceSetWitnesses {
    pub(super) fn capture(
        &mut self,
        callback: &RetainedSpawnResourceSet,
    ) -> Result<[u8; 32], &'static str> {
        let root = callback.published_callable();
        let PublishedNode::Function(function) = root.node() else {
            return Err("resource_set_callback_graph");
        };
        let code = &function.code;
        let arena = root.arena();
        let dependencies = arena
            .edges(code.dependencies)
            .map_err(|_| "resource_set_callback_graph")?;
        if root.original_slot().is_none()
            || !function.capture_names.is_empty()
            || !arena
                .edges(function.captures)
                .is_ok_and(|edges| edges.is_empty())
            || function.return_annotation.is_some()
            || function.parameters.len() > 8
            || dependencies.len() > 32
            || code.globals.len() > 8
        {
            return Err("resource_set_callback_graph");
        }
        let owner = portable_bzl_owner_witness(function.symbol.owner(), &mut self.work)
            .map_err(owner_error)?;
        let source =
            portable_bzl_source_witness(&code.source, &mut self.work).map_err(owner_error)?;
        if self.aliases.is_none() {
            self.aliases = Some(Aliases::new().ok_or("resource_set_alias_limit")?);
        }
        let aliases = self.aliases.as_mut().expect("admitted resource aliases");
        let frozen = aliases.frozen.ordinal_checkpoint();
        let synthetic = aliases.synthetic.len();
        let mut writer = GraphReceiptWriter::new(
            GraphReceiptVerb::Aquery,
            "spawn_resource_witness",
            GraphReceiptLimits::new(1, 256, 8192, 16),
        )
        .map_err(|_| "resource_set_callback_graph")?;
        let result = writer
            .record(1, |row| {
                row.field(1, |value| value.u32(aliases.ordinal(root)?))?;
                row.field(2, |value| value.bytes(&owner))?;
                row.field(3, |value| value.bytes(&source))?;
                row.field(4, |value| match function.symbol.name() {
                    FunctionSymbolName::Exported(name) => value.text(name),
                    FunctionSymbolName::Local(ordinal) => value.u64(*ordinal),
                })?;
                row.field(5, |value| value.text(&code.name))?;
                row.field(6, |value| {
                    value.bytes_parts([
                        &code.definition.start.to_be_bytes(),
                        &code.definition.end.to_be_bytes(),
                    ])
                })?;
                row.field(7, |value| {
                    write_parameters(value, root, &function.parameters, aliases)
                })?;
                row.field(8, |value| {
                    value.sequence(dependencies.len(), |items| {
                        for edge in dependencies.iter() {
                            let dependency = arena.resolve(edge).map_err(|_| UNSUPPORTED)?;
                            items.item(|value| {
                                write_dependency(value, &dependency, aliases, true)
                            })?;
                        }
                        Ok(())
                    })
                })?;
                row.field(9, |value| {
                    value.sequence(code.globals.len(), |items| {
                        for global in &*code.globals {
                            items.item(|value| {
                                value.record(1, |row| {
                                    row.field(1, |value| value.text(&global.name))?;
                                    row.field(2, |value| {
                                        value.u32(match global.access {
                                            CallableGlobalAccess::Read => 1,
                                            CallableGlobalAccess::Write => 2,
                                            CallableGlobalAccess::ReadWrite => 3,
                                        })
                                    })?;
                                    row.field(3, |value| match global.value {
                                        None => value.absent(),
                                        Some(edge) => {
                                            let binding =
                                                arena.resolve(edge).map_err(|_| UNSUPPORTED)?;
                                            value.present(|value| {
                                                write_dependency(value, &binding, aliases, true)
                                            })
                                        }
                                    })
                                })
                            })?;
                        }
                        Ok(())
                    })
                })
            })
            .and_then(|()| writer.finish());
        match result {
            Ok(digest) => Ok(digest.sha256),
            Err(_) => {
                aliases.frozen.discard_ordinals_after(frozen);
                while aliases.synthetic.len() > synthetic {
                    let _ = aliases.synthetic.pop();
                }
                Err("resource_set_callback_graph")
            }
        }
    }
}

fn write_parameters(
    output: GraphReceiptValue<'_>,
    parent: &PublishedValueRef,
    parameters: &[PublishedParameter],
    aliases: &mut Aliases,
) -> Written {
    output.sequence(parameters.len(), |items| {
        for parameter in parameters {
            if parameter.annotation.is_some() {
                return Err(UNSUPPORTED);
            }
            items.item(|value| {
                value.record(1, |row| {
                    row.field(1, |value| value.text(&parameter.name))?;
                    row.field(2, |value| {
                        value.u32(match parameter.mode {
                            CallableParameterMode::PositionalOnly => 1,
                            CallableParameterMode::PositionalOrNamed => 2,
                            CallableParameterMode::NamedOnly => 3,
                            CallableParameterMode::Args => 4,
                            CallableParameterMode::Kwargs => 5,
                        })
                    })?;
                    row.field(3, |value| match parameter.requirement {
                        PublishedParameterRequirement::Required => value.u32(1),
                        PublishedParameterRequirement::Optional => value.u32(2),
                        PublishedParameterRequirement::Variadic => value.u32(3),
                        PublishedParameterRequirement::Defaulted(edge) => {
                            let default = parent.arena().resolve(edge).map_err(|_| UNSUPPORTED)?;
                            value.present(|value| write_dependency(value, &default, aliases, false))
                        }
                    })
                })
            })?;
        }
        Ok(())
    })
}

fn write_dependency(
    output: GraphReceiptValue<'_>,
    dependency: &PublishedValueRef,
    aliases: &mut Aliases,
    allow_intrinsic: bool,
) -> Written {
    output.record(1, |row| {
        row.field(1, |value| value.u32(aliases.ordinal(dependency)?))?;
        row.field(2, |value| match dependency.node() {
            PublishedNode::Leaf(leaf) => match leaf.scalar().ok_or(UNSUPPORTED)? {
                PublishedScalar::None => value.absent(),
                PublishedScalar::Boolean(boolean) => value.boolean(boolean),
                PublishedScalar::String(text) => value.text(text),
            },
            PublishedNode::Native(atom) if atom.value().original_origin().is_none() => {
                match atom.value().kind() {
                    AnalysisValueKind::None => value.absent(),
                    AnalysisValueKind::Boolean(boolean) => value.boolean(boolean),
                    AnalysisValueKind::String(text) => value.text(text),
                    AnalysisValueKind::Number(AnalysisNumber::Float(bits)) => value.u64(*bits),
                    AnalysisValueKind::Number(AnalysisNumber::Integer(integer)) => {
                        value.record(1, |row| {
                            row.field(1, |value| value.boolean(integer.is_negative()))?;
                            row.field(2, |value| value.bytes(integer.magnitude()))
                        })
                    }
                    _ => Err(UNSUPPORTED),
                }
            }
            PublishedNode::Intrinsic(intrinsic)
                if allow_intrinsic
                    && intrinsic.api.canonical() == "starlark.universe.max"
                    && intrinsic.api.version() == 1
                    && intrinsic.receiver.is_none()
                    && intrinsic.return_annotation.is_none()
                    && intrinsic.parameters.len() == 2 =>
            {
                value.record(2, |row| {
                    row.field(1, |value| value.text(intrinsic.api.canonical()))?;
                    row.field(2, |value| value.u32(intrinsic.api.version()))?;
                    row.field(3, |value| {
                        write_parameters(value, dependency, &intrinsic.parameters, aliases)
                    })
                })
            }
            _ => Err(UNSUPPORTED),
        })
    })
}
