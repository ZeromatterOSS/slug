//! A bounded wire view of sealed provider and list bodies.
use std::mem::size_of;

use starlark_map::Hashed;
use starlark_map::reversible_index::Entry;
use starlark_map::reversible_index::ReversibleIndex;
use starlark_map::small_map::BoundedMapError;
use starlark_map::small_map::SmallMap;

use crate::AnalysisArtifact;
use crate::AnalysisValue;
use crate::AnalysisValueKind;
use crate::CallableSourceAuthority;
use crate::ProviderIdentity;
use crate::analysis_value::owner_witness::WitnessBudget;
use crate::analysis_value::owner_witness::WitnessError;
use crate::analysis_value::owner_witness::WitnessWriter;
use crate::analysis_value::owner_witness::write_file_artifact;
use crate::published_value::FunctionEvaluationOwner;
use crate::published_value::NODE_LIMIT;
use crate::published_value::PublishedEdges;
use crate::published_value::PublishedNode;
use crate::published_value::PublishedProvider;
use crate::published_value::PublishedScalar;
use crate::published_value::PublishedValueError;
use crate::published_value::PublishedValueIdentity;
use crate::published_value::PublishedValueRef;
use crate::published_value::SealedOccurrenceResolver;
use crate::published_value::callable_witness::write_bzl_callable_definition;

type Result<T = ()> = std::result::Result<T, WitnessError>;
type AuthorityWitness<'a, T> = dyn FnMut(&T, &mut WitnessBudget) -> Result<[u8; 32]> + 'a;

struct CallableAuthorities<'a> {
    owner: &'a mut AuthorityWitness<'a, FunctionEvaluationOwner>,
    source: &'a mut AuthorityWitness<'a, CallableSourceAuthority>,
}

struct CallableGraph<'a> {
    authorities: CallableAuthorities<'a>,
    // The frozen resolver and the synthetic descriptor table keep distinct
    // physical keys. Both name positions in this one definition stream.
    frozen_definitions: Vec<u16>,
}

impl<'a> CallableGraph<'a> {
    fn reserve(
        authorities: CallableAuthorities<'a>,
        count: usize,
        budget: &mut WitnessBudget,
        scratch: &mut usize,
    ) -> Result<Self> {
        let quote = count
            .checked_mul(size_of::<u16>())
            .and_then(|bytes| bytes.checked_add(size_of::<Self>()))
            .and_then(|bytes| bytes.checked_add(size_of::<WitnessWriter<'_>>()))
            .ok_or(WitnessError::Limit)?;
        let available = scratch.checked_sub(quote).ok_or(WitnessError::Limit)?;
        budget.charge(1, quote)?;
        let mut frozen_definitions = Vec::new();
        frozen_definitions.try_reserve_exact(count).map_err(|_| WitnessError::Limit)?;
        if frozen_definitions.capacity() != count {
            return Err(WitnessError::Limit);
        }
        *scratch = available;
        Ok(Self { authorities, frozen_definitions })
    }

    fn definition(
        frozen_definitions: &mut Vec<u16>,
        frozen: u32,
        next: usize,
        budget: &mut WitnessBudget,
    ) -> Result<u32> {
        budget.charge(1, 0)?;
        let frozen = frozen as usize;
        if let Some(&definition) = frozen_definitions.get(frozen) {
            return Ok(u32::from(definition));
        }
        if frozen != frozen_definitions.len() {
            return Err(WitnessError::Invalid);
        }
        if frozen == frozen_definitions.capacity() {
            return Err(WitnessError::Limit);
        }
        let definition = u16::try_from(next).map_err(|_| WitnessError::Limit)?;
        frozen_definitions.push(definition);
        Ok(u32::from(definition))
    }
}
type WideDescriptors = SmallMap<PublishedValueIdentity, u32>;
type PackedIndex = ReversibleIndex<PublishedValueIdentity, 2, 4>;

struct PackedDescriptors {
    index: PackedIndex,
    aliases: Vec<u32>,
}

struct Registry<D> {
    descriptors: D,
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
/// Charge the actual reservation. The caller's scratch ceiling and remaining
/// witness bytes both bound any temporary original decoding.
#[doc(hidden)]
pub fn closed_original_graph_witness(
    roots: &[&PublishedValueRef],
    budget: &mut WitnessBudget,
    descriptors: usize,
    scratch_bytes: usize,
) -> Result<[u8; 32]> {
    closed_original_graph(roots, budget, descriptors, scratch_bytes, None)
}

/// Project an ordered sealed BzlLoad graph with an authenticated owner and
/// source for every callable. Frozen and synthetic values share definition
/// ordinals. The caller separately proves operand and execution roles.
#[doc(hidden)]
pub fn closed_original_graph_with_bzl_callables(
    roots: &[&PublishedValueRef],
    budget: &mut WitnessBudget,
    descriptors: usize,
    scratch_bytes: usize,
    mut owner_witness: impl FnMut(&FunctionEvaluationOwner, &mut WitnessBudget) -> Result<[u8; 32]>,
    mut source_witness: impl FnMut(&CallableSourceAuthority, &mut WitnessBudget) -> Result<[u8; 32]>,
) -> Result<[u8; 32]> {
    let authorities = CallableAuthorities {
        owner: &mut owner_witness,
        source: &mut source_witness,
    };
    closed_original_graph(roots, budget, descriptors, scratch_bytes, Some(authorities))
}

fn closed_original_graph(
    roots: &[&PublishedValueRef],
    budget: &mut WitnessBudget,
    descriptors: usize,
    scratch_bytes: usize,
    callables: Option<CallableAuthorities<'_>>,
) -> Result<[u8; 32]> {
    if descriptors > NODE_LIMIT {
        return Err(WitnessError::Limit);
    }
    // Each descriptor is a row in one of these sealed arena closures. Shared
    // imports and repeated roots can only overcount. Keep the caller's cap.
    let mut reachable = 0usize;
    for root in roots {
        budget.charge(1, 0)?;
        reachable = reachable.saturating_add(root.arena().0.projection_rows);
    }
    let descriptors = descriptors.min(reachable);
    if prefer_packed_descriptors(descriptors) {
        write_graph::<PackedDescriptors>(roots, budget, descriptors, scratch_bytes, callables)
    } else {
        write_graph::<WideDescriptors>(roots, budget, descriptors, scratch_bytes, callables)
    }
}

fn prefer_packed_descriptors(count: usize) -> bool {
    PackedDescriptors::quote(count)
        .zip(WideDescriptors::quote(count))
        .is_some_and(|((packed_work, packed), (wide_work, wide))| {
            packed_work < wide_work
                && packed
                    .checked_add(size_of::<Registry<PackedDescriptors>>())
                    .zip(wide.checked_add(size_of::<Registry<WideDescriptors>>()))
                    .is_some_and(|(packed, wide)| packed <= wide)
        })
}

fn write_graph<D: DescriptorIndex>(
    roots: &[&PublishedValueRef],
    budget: &mut WitnessBudget,
    descriptors: usize,
    mut scratch_bytes: usize,
    callables: Option<CallableAuthorities<'_>>,
) -> Result<[u8; 32]> {
    let mut callables = callables
        .map(|authorities| CallableGraph::reserve(authorities, descriptors, budget, &mut scratch_bytes))
        .transpose()?;
    let mut registry = Registry::<D>::new(budget, descriptors, scratch_bytes)?;
    let domain: &[u8] = if callables.is_some() {
        b"slug-closed-original-bzl-callables-v1"
    } else {
        b"slug-closed-original-graph-v1"
    };
    let mut wire = WitnessWriter::new(budget, domain)?;
    wire.count(roots.len())?;
    for &root in roots {
        let ordinal = registry.ordinal(wire.budget(), root, callables.as_mut())?;
        wire.count(ordinal as usize)?;
    }
    let mut next = 0;
    while next < registry.primary.len() {
        // All body edges name first-encounter ordinals. Graph depth never
        // becomes call-stack depth or writer nesting depth.
        let root = registry.primary(next)?.clone();
        wire.tag(0)?;
        registry.write_body(&mut wire, &root, callables.as_mut())?;
        next += 1;
    }
    wire.tag(1)?;
    registry.validate_alternates(wire.budget(), callables.as_mut())?;
    Ok(wire.finish())
}

// Insert only after the corresponding frozen original has a paid ordinal.
// Both layouts expose descriptor rows in first encounter order.
trait DescriptorIndex: Sized {
    fn quote(count: usize) -> Option<(usize, usize)>;

    fn allocate(count: usize, budget: &mut WitnessBudget) -> Result<Self>;

    fn ordinal(
        &mut self,
        key: Hashed<PublishedValueIdentity>,
        limit: usize,
        budget: &mut WitnessBudget,
        identify: impl FnOnce(&mut WitnessBudget) -> Result<u32>,
    ) -> Result<(u32, Option<usize>)>;

    fn row(&self, position: usize) -> Option<(&PublishedValueIdentity, u32)>;
}

impl DescriptorIndex for WideDescriptors {
    fn quote(count: usize) -> Option<(usize, usize)> {
        Self::fresh_reservation_quote(count)
    }

    fn allocate(count: usize, budget: &mut WitnessBudget) -> Result<Self> {
        Self::try_with_capacity_bounded(count, &mut |work, _| budget.charge(work, 0))
            .map_err(map_error)
    }

    fn ordinal(
        &mut self,
        key: Hashed<PublishedValueIdentity>,
        limit: usize,
        budget: &mut WitnessBudget,
        identify: impl FnOnce(&mut WitnessBudget) -> Result<u32>,
    ) -> Result<(u32, Option<usize>)> {
        if let Some(prior) = self
            .get_hashed_bounded(
                key.hash(),
                |candidate| Ok(candidate == key.key()),
                |work, _| budget.charge(work, 0),
            )
            .map_err(map_error)?
        {
            return Ok((*prior, None));
        }
        let position = self.len();
        if position == limit {
            return Err(WitnessError::Limit);
        }
        let alias = identify(budget)?;
        self.try_insert_unique_hashed_bounded(key, alias, |work, bytes| {
            if bytes != 0 {
                return Err(WitnessError::Limit);
            }
            budget.charge(work, 0)
        })
        .map_err(map_error)?;
        Ok((alias, Some(position)))
    }

    fn row(&self, position: usize) -> Option<(&PublishedValueIdentity, u32)> {
        self.get_index(position).map(|(key, &alias)| (key, alias))
    }
}

impl DescriptorIndex for PackedDescriptors {
    fn quote(count: usize) -> Option<(usize, usize)> {
        let (work, bytes) = PackedIndex::quote(count)?;
        Some((
            work,
            bytes.checked_add(count.checked_mul(size_of::<u32>())?)?,
        ))
    }

    fn allocate(count: usize, budget: &mut WitnessBudget) -> Result<Self> {
        let (work, _) = Self::quote(count).ok_or(WitnessError::Limit)?;
        budget.charge(work, 0)?;
        let index = PackedIndex::try_new(count).ok_or(WitnessError::Limit)?;
        let mut aliases = Vec::new();
        aliases
            .try_reserve_exact(count)
            .map_err(|_| WitnessError::Limit)?;
        if aliases.capacity() != count {
            return Err(WitnessError::Limit);
        }
        Ok(Self { index, aliases })
    }

    fn ordinal(
        &mut self,
        key: Hashed<PublishedValueIdentity>,
        limit: usize,
        budget: &mut WitnessBudget,
        identify: impl FnOnce(&mut WitnessBudget) -> Result<u32>,
    ) -> Result<(u32, Option<usize>)> {
        match self.index.entry(key, || budget.charge(1, 0))? {
            Entry::Found(position) => Ok((self.aliases[position], None)),
            Entry::Vacant(entry) => {
                if self.aliases.len() == limit {
                    return Err(WitnessError::Limit);
                }
                let alias = identify(budget)?;
                // Pay the ordered entry and its associated alias before append.
                let position = entry
                    .insert(|| budget.charge(2, 0))?
                    .ok_or(WitnessError::Limit)?;
                debug_assert_eq!(position, self.aliases.len());
                self.aliases.push(alias);
                Ok((alias, Some(position)))
            }
        }
    }

    fn row(&self, position: usize) -> Option<(&PublishedValueIdentity, u32)> {
        Some((self.index.key(position)?, self.aliases[position]))
    }
}

impl<D: DescriptorIndex> Registry<D> {
    fn new(budget: &mut WitnessBudget, count: usize, scratch: usize) -> Result<Self> {
        let graph = D::quote(count)
            .and_then(|(_, bytes)| bytes.checked_add(count.checked_mul(size_of::<u32>())?))
            .and_then(|bytes| bytes.checked_add(size_of::<Self>()))
            .ok_or(WitnessError::Limit)?;
        let (init_work, resolver_bytes) =
            SealedOccurrenceResolver::initial_index_quote(count).ok_or(WitnessError::Limit)?;
        let storage = graph
            .checked_add(resolver_bytes)
            .filter(|&total| total <= scratch)
            .ok_or(WitnessError::Limit)?;
        budget.charge(
            init_work.checked_add(1).ok_or(WitnessError::Limit)?,
            storage,
        )?;
        let resolver = SealedOccurrenceResolver::new(count, budget.remaining().0, scratch - graph)
            .map_err(original_error)?;
        let descriptors = D::allocate(count, budget)?;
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

    fn ordinal(
        &mut self,
        budget: &mut WitnessBudget,
        original: &PublishedValueRef,
        callables: Option<&mut CallableGraph<'_>>,
    ) -> Result<u32> {
        let frozen_definitions = callables.map(|graph| &mut graph.frozen_definitions);
        self.ordinal_with_frozen_definitions(budget, original, frozen_definitions)
    }

    fn ordinal_with_frozen_definitions(
        &mut self,
        budget: &mut WitnessBudget,
        original: &PublishedValueRef,
        frozen_definitions: Option<&mut Vec<u16>>,
    ) -> Result<u32> {
        budget.charge(1, 0)?;
        let primary = &mut self.primary;
        let resolver = &mut self.resolver;
        let (alias, position) = self.descriptors.ordinal(
            Hashed::new(original.identity()),
            primary.capacity(),
            budget,
            |budget| {
                if frozen_definitions.is_some() && original.original_slot().is_none() {
                    return u32::try_from(primary.len()).map_err(|_| WitnessError::Limit);
                }
                let (work, bytes) = budget.remaining();
                let (occurrence, [work, bytes]) =
                    resolver.identify_bounded_for_closed_witness(original, work, bytes);
                budget.charge(work, bytes)?;
                let alias = occurrence
                    .map_err(original_error)?
                    .ok_or(WitnessError::Unsupported)?
                    .ordinal();
                if let Some(frozen_definitions) = frozen_definitions {
                    return CallableGraph::definition(frozen_definitions, alias, primary.len(), budget);
                }
                if alias as usize > primary.len() {
                    return Err(WitnessError::Invalid);
                }
                Ok(alias)
            },
        )?;
        if let Some(position) = position
            && alias as usize == primary.len()
        {
            primary.push(position as u32);
        }
        Ok(alias)
    }

    fn primary(&self, ordinal: usize) -> Result<&PublishedValueRef> {
        let index = *self.primary.get(ordinal).ok_or(WitnessError::Invalid)? as usize;
        self.descriptors
            .row(index)
            .map(|(key, _)| key.value())
            .ok_or(WitnessError::Invalid)
    }

    fn write_body(
        &mut self,
        wire: &mut WitnessWriter<'_>,
        original: &PublishedValueRef,
        mut callables: Option<&mut CallableGraph<'_>>,
    ) -> Result {
        if callable_body(original) && let Some(callables) = &mut callables {
            return self.write_callable(wire, original, callables, None);
        }
        match body(original)? {
            Body::Scalar(tag, text) => {
                wire.tag(tag)?;
                if let Some(text) = text {
                    wire.text(text)?;
                }
                Ok(())
            }
            Body::File(artifact) => {
                wire.tag(7)?;
                write_file_artifact(wire, artifact)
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
                    let alias = self.ordinal(wire.budget(), &child, callables.as_deref_mut())?;
                    wire.count(alias as usize)?;
                }
                Ok(())
            }
        }
    }

    fn write_callable(
        &mut self,
        wire: &mut WitnessWriter<'_>,
        original: &PublishedValueRef,
        callables: &mut CallableGraph<'_>,
        sealed_definitions: Option<usize>,
    ) -> Result {
        let CallableGraph { authorities, frozen_definitions } = callables;
        // Temporarily borrow disjoint authority and ordinal stores. The
        // authority callbacks can charge the budget but cannot insert rows.
        let ordinals = &mut *frozen_definitions;
        write_bzl_callable_definition(
            wire,
            original,
            &mut *authorities.owner,
            &mut *authorities.source,
            &mut |child, budget| {
                let alias = self.ordinal_with_frozen_definitions(budget, child, Some(ordinals))?;
                require(sealed_definitions.is_none_or(|count| count == self.primary.len()))?;
                Ok(alias)
            },
        )
    }

    fn callable_digest(
        &mut self,
        budget: &mut WitnessBudget,
        original: &PublishedValueRef,
        callables: &mut CallableGraph<'_>,
        definitions: usize,
    ) -> Result<[u8; 32]> {
        let mut wire = WitnessWriter::new(budget, b"slug-bzl-callable-alternate-body-v1")?;
        self.write_callable(&mut wire, original, callables, Some(definitions))?;
        Ok(wire.finish())
    }

    fn validate_alternates(
        &mut self,
        budget: &mut WitnessBudget,
        mut callables: Option<&mut CallableGraph<'_>>,
    ) -> Result {
        let definitions = self.primary.len();
        let mut next = 0;
        while let Some((candidate, alias)) = self.descriptors.row(next) {
            budget.charge(1, 0)?;
            let first = self.primary(alias as usize)?;
            if !first.same_original(candidate.value()) {
                let (first, candidate) = (first.clone(), candidate.value().clone());
                if (callable_body(&first) || callable_body(&candidate))
                    && let Some(callables) = &mut callables
                {
                    require(callable_body(&first) && callable_body(&candidate))?;
                    let left = self.callable_digest(budget, &first, callables, definitions)?;
                    let right = self.callable_digest(budget, &candidate, callables, definitions)?;
                    require(left == right)?;
                    next += 1;
                    continue;
                }
                match (body(&first)?, body(&candidate)?) {
                    (Body::Scalar(left, left_text), Body::Scalar(right, right_text)) => {
                        require(left == right)?;
                        compare_optional_text(budget, left_text, right_text)?;
                    }
                    (Body::File(left), Body::File(right)) => {
                        compare_file_artifacts(budget, left, right)?;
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
                            let expected = self.ordinal(budget, &left, callables.as_deref_mut())?;
                            let actual = self.ordinal(budget, &right, callables.as_deref_mut())?;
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

fn callable_body(value: &PublishedValueRef) -> bool {
    matches!(
        value.node(),
        PublishedNode::Function(_) | PublishedNode::Intrinsic(_) | PublishedNode::Code(_)
            | PublishedNode::Struct { .. } | PublishedNode::Cell { .. } | PublishedNode::Tuple(_)
    )
}

enum Body<'a> {
    Scalar(u8, Option<&'a str>),
    File(&'a AnalysisArtifact),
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
        PublishedNode::SourceArtifact(artifact) => {
            let value = value.arena().source_artifact(artifact).map_err(original_error)?;
            return file_body(value);
        }
        PublishedNode::Native(value) => return file_body(value.value()),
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

fn file_body(value: &AnalysisValue) -> Result<Body<'_>> {
    match value.kind() {
        AnalysisValueKind::Artifact(artifact) if value.original_origin().is_none() => {
            Ok(Body::File(artifact))
        }
        _ => Err(WitnessError::Unsupported),
    }
}

fn compare_file_artifacts(
    budget: &mut WitnessBudget,
    left: &AnalysisArtifact,
    right: &AnalysisArtifact,
) -> Result {
    fn label_bytes(label: &slug_identity_v2::CanonicalLabel) -> usize {
        label.package().repo().as_str().len()
            + label.package().package().as_str().len()
            + label.target().as_str().len()
            + label.mapping_id().map_or(0, |id| id.as_str().len())
    }

    fn compare_bytes(artifact: &AnalysisArtifact) -> Result<usize> {
        match artifact {
            AnalysisArtifact::Source(label) => Ok(label_bytes(label)),
            AnalysisArtifact::Derived { owner, output } => [
                label_bytes(owner.label()),
                owner.configuration().len(),
                owner.toolchain_execution_platform().map_or(0, |label| label_bytes(label)),
                output.root().configuration().canonical_bytes().len(),
                output.root().path().len(),
                output.path().len(),
            ]
            .into_iter()
            .try_fold(0usize, usize::checked_add)
            .ok_or(WitnessError::Limit),
            AnalysisArtifact::WorkspaceStatus(_) => Err(WitnessError::Unsupported),
        }
    }

    budget.charge(1, compare_bytes(left)?.min(compare_bytes(right)?))?;
    let matched = match (left, right) {
        (AnalysisArtifact::Source(left), AnalysisArtifact::Source(right)) => left == right,
        (
            AnalysisArtifact::Derived { owner: left_owner, output: left },
            AnalysisArtifact::Derived { owner: right_owner, output: right },
        ) => {
            left_owner.label() == right_owner.label()
                && left_owner.configuration() == right_owner.configuration()
                && left_owner.toolchain_execution_platform()
                    == right_owner.toolchain_execution_platform()
                && left.kind() == right.kind()
                && left.metadata() == right.metadata()
                && left.root().configuration().canonical_bytes()
                    == right.root().configuration().canonical_bytes()
                && left.root().path() == right.root().path()
                && left.path() == right.path()
        }
        _ => false,
    };
    require(matched)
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

#[cfg(test)]
pub(super) fn witness_in_both_descriptor_layouts(
    root: &PublishedValueRef,
) -> (Result<[u8; 32]>, Result<[u8; 32]>) {
    let roots = &[root];
    let budget = || WitnessBudget::new(4096, 64 << 10);
    (
        write_graph::<WideDescriptors>(roots, &mut budget(), 128, 24 << 10, None),
        write_graph::<PackedDescriptors>(roots, &mut budget(), 128, 24 << 10, None),
    )
}

#[test]
fn descriptor_reservation_keeps_the_wide_lane() {
    assert!(!prefer_packed_descriptors(16));
    assert!(prefer_packed_descriptors(128));
    assert!(prefer_packed_descriptors(4096));
    assert!(!prefer_packed_descriptors(PackedIndex::MAX_CAPACITY + 1));
    assert!(WideDescriptors::quote(NODE_LIMIT).is_some());
}
