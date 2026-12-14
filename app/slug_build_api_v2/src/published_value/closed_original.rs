//! A bounded wire view of sealed provider and list bodies.
use std::mem::size_of;

use starlark_map::Hashed;
use starlark_map::small_map::BoundedMapError;
use starlark_map::small_map::SmallMap;

use crate::ProviderIdentity;
use crate::analysis_value::owner_witness::WitnessBudget;
use crate::analysis_value::owner_witness::WitnessError;
use crate::analysis_value::owner_witness::WitnessWriter;
use crate::published_value::NODE_LIMIT;
use crate::published_value::PublishedEdges;
use crate::published_value::PublishedNode;
use crate::published_value::PublishedProvider;
use crate::published_value::PublishedScalar;
use crate::published_value::PublishedValueError;
use crate::published_value::PublishedValueIdentity;
use crate::published_value::PublishedValueRef;
use crate::published_value::SealedOccurrenceResolver;

type Result<T = ()> = std::result::Result<T, WitnessError>;
type Descriptors = SmallMap<PublishedValueIdentity, u32>;

struct Registry {
    descriptors: Descriptors,
    primary: Vec<u32>,
    resolver: SealedOccurrenceResolver,
}

fn map_error(error: BoundedMapError<WitnessError>) -> WitnessError {
    match error {
        BoundedMapError::Operation(error) => error,
        _ => WitnessError::Limit,
    }
}

fn original_error(error: PublishedValueError) -> WitnessError {
    match error {
        PublishedValueError::Limit(_) => WitnessError::Limit,
        PublishedValueError::Unsupported(_) => WitnessError::Unsupported,
        _ => WitnessError::Invalid,
    }
}

/// One shared frozen alias domain for ordered roots. The borrowed original
/// bindings stay live until the last descriptor view has been validated.
/// Charges the caller's complete scratch envelope once, including resolver
/// backing and transient decoding. The caller chooses both hard bounds.
#[doc(hidden)]
pub fn closed_original_graph_witness(
    roots: &[&PublishedValueRef],
    budget: &mut WitnessBudget,
    descriptors: usize,
    scratch_bytes: usize,
) -> Result<[u8; 32]> {
    let mut registry = Registry::new(budget, descriptors, scratch_bytes)?;
    let mut wire = WitnessWriter::new(budget, b"slug-closed-original-graph-v1")?;
    wire.count(roots.len())?;
    for &root in roots {
        let ordinal = registry.ordinal(wire.budget(), root)?;
        wire.count(ordinal as usize)?;
    }
    let mut next = 0;
    while next < registry.primary.len() {
        // All body edges name first-encounter ordinals. Graph depth never
        // becomes call-stack depth or writer nesting depth.
        let root = registry.primary(next)?.clone();
        wire.tag(0)?;
        registry.write_body(&mut wire, &root)?;
        next += 1;
    }
    wire.tag(1)?;
    registry.validate_alternates(wire.budget())?;
    Ok(wire.finish())
}

impl Registry {
    fn new(budget: &mut WitnessBudget, count: usize, scratch: usize) -> Result<Self> {
        if count > NODE_LIMIT {
            return Err(WitnessError::Limit);
        }
        let decoder = Descriptors::storage_bytes_for_capacity(count)
            .and_then(|bytes| bytes.checked_add(count.checked_mul(size_of::<u32>())?))
            .and_then(|bytes| bytes.checked_add(size_of::<Self>()))
            .and_then(|bytes| scratch.checked_sub(bytes))
            .ok_or(WitnessError::Limit)?;
        let init_work = SealedOccurrenceResolver::initial_index_quote(count)
            .and_then(|(work, _)| work.checked_add(1))
            .ok_or(WitnessError::Limit)?;
        budget.charge(init_work, scratch)?;
        let resolver = SealedOccurrenceResolver::new(count, budget.remaining().0, decoder)
            .map_err(original_error)?;
        let descriptors = Descriptors::try_with_capacity_bounded(count, &mut |work, _bytes| {
            budget.charge(work, 0)
        })
        .map_err(map_error)?;
        let mut primary = Vec::new();
        primary
            .try_reserve_exact(count)
            .map_err(|_| WitnessError::Limit)?;
        if primary.capacity() != count {
            return Err(WitnessError::Limit);
        }
        Ok(Self {
            descriptors,
            primary,
            resolver,
        })
    }

    fn ordinal(&mut self, budget: &mut WitnessBudget, original: &PublishedValueRef) -> Result<u32> {
        budget.charge(1, 0)?;
        let key = Hashed::new(original.identity());
        if let Some(prior) = self
            .descriptors
            .get_hashed_bounded(
                key.hash(),
                |candidate| Ok(candidate == key.key()),
                |work, _| budget.charge(work, 0),
            )
            .map_err(map_error)?
        {
            return Ok(*prior);
        }
        let at = self.descriptors.len();
        if at == self.primary.capacity() {
            return Err(WitnessError::Limit);
        }
        // Do not create an occurrence from a synthetic or unproved slot.
        // Keep the resolver's limit aligned with the caller before doing
        // work, and report the actual debit even on a refusal.
        let remaining = budget.remaining().0;
        self.resolver
            .charge_terminal_work(self.resolver.remaining_work().saturating_sub(remaining))
            .map_err(original_error)?;
        let before = self.resolver.remaining_work();
        let occurrence = self.resolver.identify(original);
        budget.charge(before - self.resolver.remaining_work(), 0)?;
        let alias = occurrence
            .map_err(original_error)?
            .ok_or(WitnessError::Unsupported)?
            .ordinal();
        let index = alias as usize;
        if index > self.primary.len() {
            return Err(WitnessError::Invalid);
        }
        self.descriptors
            .try_insert_unique_hashed_bounded(key, alias, |work, bytes| {
                if bytes != 0 {
                    return Err(WitnessError::Limit);
                }
                budget.charge(work, 0)
            })
            .map_err(map_error)?;
        if index == self.primary.len() {
            self.primary.push(at as u32);
        }
        Ok(alias)
    }

    fn primary(&self, ordinal: usize) -> Result<&PublishedValueRef> {
        let index = *self.primary.get(ordinal).ok_or(WitnessError::Invalid)? as usize;
        self.descriptors
            .get_index(index)
            .map(|(key, _)| key.value())
            .ok_or(WitnessError::Invalid)
    }

    fn write_body(&mut self, wire: &mut WitnessWriter<'_>, original: &PublishedValueRef) -> Result {
        match body(original)? {
            Body::Scalar(tag, text) => {
                wire.tag(tag)?;
                if let Some(text) = text {
                    wire.text(text)?;
                }
                Ok(())
            }
            Body::Children { provider, edges } => {
                if let Some(provider) = provider {
                    wire.tag(5)?;
                    let (source, name) = identity(provider.identity.as_ref());
                    wire.tag(u8::from(source.is_some()))?;
                    if let Some(source) = source {
                        wire.text(source)?;
                    }
                    wire.text(name)?;
                    wire.tag(u8::from(provider.has_schema))?;
                    wire.count(provider.names.len())?;
                    for name in provider.names.iter() {
                        wire.text(name)?;
                    }
                } else {
                    wire.tag(4)?;
                }
                wire.count(edges.len())?;
                for edge in edges.iter() {
                    let child = original.arena().resolve(edge).map_err(original_error)?;
                    let alias = self.ordinal(wire.budget(), &child)?;
                    wire.count(alias as usize)?;
                }
                Ok(())
            }
        }
    }

    fn validate_alternates(&mut self, budget: &mut WitnessBudget) -> Result {
        let definitions = self.primary.len();
        let mut next = 0;
        while let Some((candidate, &alias)) = self.descriptors.get_index(next) {
            budget.charge(1, 0)?;
            let first = self.primary(alias as usize)?;
            if !first.same_original(candidate.value()) {
                let (first, candidate) = (first.clone(), candidate.value().clone());
                match (body(&first)?, body(&candidate)?) {
                    (Body::Scalar(left, left_text), Body::Scalar(right, right_text)) => {
                        require(left == right)?;
                        compare_optional_text(budget, left_text, right_text)?;
                    }
                    (
                        Body::Children {
                            provider: left,
                            edges: left_edges,
                        },
                        Body::Children {
                            provider: right,
                            edges: right_edges,
                        },
                    ) => {
                        compare_provider(budget, left, right)?;
                        require(left_edges.len() == right_edges.len())?;
                        for (left, right) in left_edges.iter().zip(right_edges.iter()) {
                            let left = first.arena().resolve(left).map_err(original_error)?;
                            let right = candidate.arena().resolve(right).map_err(original_error)?;
                            let expected = self.ordinal(budget, &left)?;
                            let actual = self.ordinal(budget, &right)?;
                            require(expected == actual && self.primary.len() == definitions)?;
                        }
                    }
                    _ => return Err(WitnessError::Unsupported),
                }
            }
            next += 1;
        }
        Ok(())
    }
}

enum Body<'a> {
    Scalar(u8, Option<&'a str>),
    Children {
        provider: Option<&'a PublishedProvider>,
        edges: PublishedEdges<'a>,
    },
}

fn body(value: &PublishedValueRef) -> Result<Body<'_>> {
    let (provider, range) = match value.node() {
        PublishedNode::Leaf(leaf) => {
            return match leaf.scalar().ok_or(WitnessError::Unsupported)? {
                PublishedScalar::None => Ok(Body::Scalar(0, None)),
                PublishedScalar::Boolean(value) => Ok(Body::Scalar(1 + u8::from(value), None)),
                PublishedScalar::String(text) => Ok(Body::Scalar(3, Some(text))),
            };
        }
        PublishedNode::List(range) => (None, *range),
        PublishedNode::Provider(provider) if provider.files_to_run.is_none() => {
            (Some(provider), provider.values)
        }
        _ => return Err(WitnessError::Unsupported),
    };
    let edges = value.arena().edges(range).map_err(original_error)?;
    if provider.is_some_and(|provider| provider.names.len() != edges.len()) {
        return Err(WitnessError::Invalid);
    }
    Ok(Body::Children { provider, edges })
}

fn require(matched: bool) -> Result {
    if matched {
        Ok(())
    } else {
        Err(WitnessError::Unsupported)
    }
}

fn compare_text(budget: &mut WitnessBudget, left: &str, right: &str) -> Result {
    budget.charge(1, left.len().min(right.len()))?;
    require(left == right)
}

fn compare_optional_text(
    budget: &mut WitnessBudget,
    left: Option<&str>,
    right: Option<&str>,
) -> Result {
    match (left, right) {
        (Some(left), Some(right)) => compare_text(budget, left, right),
        (None, None) => Ok(()),
        _ => Err(WitnessError::Unsupported),
    }
}

fn identity(identity: &ProviderIdentity) -> (Option<&str>, &str) {
    match identity {
        ProviderIdentity::Builtin(name) => (None, name),
        ProviderIdentity::User(id) => (Some(id.source_label()), id.exported_name()),
    }
}

fn compare_provider(
    budget: &mut WitnessBudget,
    left: Option<&PublishedProvider>,
    right: Option<&PublishedProvider>,
) -> Result {
    let (left, right) = match (left, right) {
        (None, None) => return Ok(()),
        (Some(left), Some(right)) => (left, right),
        _ => return Err(WitnessError::Unsupported),
    };
    require(left.has_schema == right.has_schema && left.names.len() == right.names.len())?;
    let (left_source, left_name) = identity(left.identity.as_ref());
    let (right_source, right_name) = identity(right.identity.as_ref());
    compare_optional_text(budget, left_source, right_source)?;
    compare_text(budget, left_name, right_name)?;
    for (left, right) in left.names.iter().zip(right.names.iter()) {
        compare_text(budget, left, right)?;
    }
    Ok(())
}
