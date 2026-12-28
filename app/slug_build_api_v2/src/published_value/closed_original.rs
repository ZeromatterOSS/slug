//! A bounded wire view of sealed provider and list bodies.
use std::cell::Cell;
use std::mem::size_of;

use compact_str::CompactString;
use dupe::Dupe;

use starlark_map::Hashed;
use starlark_map::reversible_index::Entry;
use starlark_map::reversible_index::ReversibleIndex;
use starlark_map::small_map::BoundedMapError;
use starlark_map::small_map::SmallMap;

use crate::AnalysisArtifact;
use crate::AnalysisInteger;
use crate::AnalysisNumber;
use crate::CallableSourceAuthority;
use crate::AnalysisValue;
use crate::AnalysisValueKind;
use crate::ProviderIdentity;
use crate::analysis_value::owner_witness::OriginalChargeRefusal;
use crate::analysis_value::owner_witness::WitnessBudget;
use crate::analysis_value::owner_witness::WitnessError;
use crate::analysis_value::owner_witness::WitnessObservation;
use crate::analysis_value::owner_witness::WitnessWriter;
use crate::analysis_value::owner_witness::write_file_artifact;
use crate::published_value::FunctionEvaluationOwner;
use crate::published_value::FunctionOwnerDomain;
use crate::published_value::NODE_LIMIT;
use crate::published_value::callable_witness::write_bzl_callable_definition;
use crate::published_value::callable_witness::write_configured_callable_definition;
use crate::published_value::callable_witness::write_struct_fields;
use crate::published_value::PublishedEdges;
use crate::published_value::PublishedNode;
use crate::published_value::PublishedProvider;
use crate::published_value::PublishedScalar;
use crate::published_value::PublishedValueError;
use crate::published_value::PublishedValueIdentity;
use crate::published_value::PublishedValueRef;
use crate::published_value::equality::ClosedWitnessOccurrences;

#[path = "file_depset_witness.rs"]
mod file_depset_witness;
pub use file_depset_witness::AuthoredFileDepset;
use file_depset_witness::CompactSealedFileAuthority;
use file_depset_witness::FileAliasIndex;
use file_depset_witness::FileAliases;
use file_depset_witness::FileRoots;

type Result<T = ()> = std::result::Result<T, WitnessError>;
type AuthorityWitness<'a, T> = dyn FnMut(&T, &mut WitnessBudget) -> Result<[u8; 32]> + 'a;

// Keep the original two borrowed authority pointers in Walk. Older closed
// graphs never admit a configured owner, including their refusal debit.
trait CallableOwners {
    fn allows_configured_rule(&self) -> bool { false }
    fn prove(&mut self, owner: &FunctionEvaluationOwner, budget: &mut WitnessBudget, scratch: usize) -> Result<[u8; 32]>;
}

impl<F> CallableOwners for F
where F: FnMut(&FunctionEvaluationOwner, &mut WitnessBudget) -> Result<[u8; 32]>,
{
    fn prove(&mut self, owner: &FunctionEvaluationOwner, budget: &mut WitnessBudget, _scratch: usize) -> Result<[u8; 32]> {
        self(owner, budget)
    }
}

struct ConfiguredCallableOwners<F>(F);

impl<F> CallableOwners for ConfiguredCallableOwners<F>
where F: FnMut(&FunctionEvaluationOwner, &mut WitnessBudget, usize) -> Result<[u8; 32]>,
{
    fn allows_configured_rule(&self) -> bool { true }
    fn prove(&mut self, owner: &FunctionEvaluationOwner, budget: &mut WitnessBudget, scratch: usize) -> Result<[u8; 32]> {
        if owner.domain() == FunctionOwnerDomain::ConfiguredRule {
            // The outer registry is paused. Only its current physically free
            // scratch may be borrowed while proving this immutable owner.
            budget.with_scratch_limit(scratch, |budget, effective| (self.0)(owner, budget, effective))
        } else {
            (self.0)(owner, budget, scratch)
        }
    }
}

struct CallableAuthorities<'a> {
    owner: &'a mut (dyn CallableOwners + 'a),
    source: &'a mut AuthorityWitness<'a, CallableSourceAuthority>,
}

struct MixedAliases {
    // The existing resolver indexes frozen occurrences only. Its ranks map
    // into the same definition stream used by exact synthetic descriptors.
    frozen_definitions: Vec<u16>,
}

impl MixedAliases {
    fn reserve(count: usize, budget: &mut WitnessBudget, scratch: &mut usize) -> Result<Self> {
        let quote = count.checked_mul(size_of::<u16>())
            .and_then(|bytes| bytes.checked_add(size_of::<Walk<'_, '_, '_>>()))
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
        Ok(Self { frozen_definitions })
    }

    fn definition(&mut self, ordinal: u32, next: usize, budget: &mut WitnessBudget) -> Result<u32> {
        budget.charge(1, 0)?;
        let ordinal = ordinal as usize;
        if let Some(&definition) = self.frozen_definitions.get(ordinal) {
            return Ok(u32::from(definition));
        }
        if ordinal != self.frozen_definitions.len() {
            return Err(WitnessError::Invalid);
        }
        if ordinal == self.frozen_definitions.capacity() {
            return Err(WitnessError::Limit);
        }
        let definition = u16::try_from(next).map_err(|_| WitnessError::Limit)?;
        self.frozen_definitions.push(definition);
        Ok(u32::from(definition))
    }
}

struct Walk<'a, 'p, 'c> {
    locate_roots: Option<&'a [&'a PublishedValueRef]>,
    phase: &'p mut dyn FnMut(WitnessObservation<'_>),
    mixed: Option<MixedAliases>,
    callables: Option<CallableAuthorities<'c>>,
}
type WideDescriptors = SmallMap<PublishedValueIdentity, u32>;
type PackedIndex = ReversibleIndex<PublishedValueIdentity, 2, 4>;

type PackedDescriptors = PackedDescriptorRows<false>;
type ReusableDescriptors = PackedDescriptorRows<true>;

struct PackedDescriptorRows<const REUSE: bool> {
    index: PackedIndex,
    aliases: Vec<u32>,
}

struct ProgressiveDescriptors {
    rows: WideDescriptors,
    row_bytes: usize,
    limit: usize,
    scratch: ProgressiveScratch,
}

struct ProgressiveScratch {
    free: usize,
    ordinal_bytes: usize,
}

struct Registry<D> {
    descriptors: D,
    primary: Vec<u32>,
    resolver: ClosedWitnessOccurrences,
}

pub(in crate::published_value) fn map_error(error: BoundedMapError<WitnessError>) -> WitnessError {
    match error {
        BoundedMapError::Operation(error) => error,
        _ => WitnessError::Limit,
    }
}

pub(in crate::published_value) fn original_error(error: PublishedValueError) -> WitnessError {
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
    closed_original_graph_witness_at(
        roots, budget, descriptors, scratch_bytes, false, false, &mut |_| {},
    )
}

/// Project related sealed recipe and provider roots in one ordered graph.
/// Frozen and synthetic keys share a canonical definition stream. Loading
/// must authenticate all callable owners and sources under this same budget.
/// Native operands and their join to the surrounding owner tuple remain the
/// caller's responsibility.
#[doc(hidden)]
pub fn closed_original_graph_with_bzl_callables(
    roots: &[&PublishedValueRef],
    budget: &mut WitnessBudget,
    descriptors: usize,
    scratch_bytes: usize,
    mut owner_witness: impl FnMut(&FunctionEvaluationOwner, &mut WitnessBudget) -> Result<[u8; 32]>,
    mut source_witness: impl FnMut(&CallableSourceAuthority, &mut WitnessBudget) -> Result<[u8; 32]>,
) -> Result<[u8; 32]> {
    closed_original_graph(roots, budget, descriptors, scratch_bytes, false, false, &mut |_| {}, Some(CallableAuthorities {
        owner: &mut owner_witness, source: &mut source_witness,
    }), None)
}

/// Write one joint graph of ordered sealed values and ordinary File depset
/// operands. The caller binds those ordered roots to exact action call slots
/// and verifies exact File roles in the same paid traversal through `verify_file`.
#[doc(hidden)]
pub fn closed_original_graph_with_file_depsets(
    roots: &[&PublishedValueRef],
    operands: &[AuthoredFileDepset<'_>],
    mut verify_file: impl FnMut(&AnalysisArtifact, &mut WitnessBudget) -> Result,
    budget: &mut WitnessBudget,
    descriptors: usize,
    aliases: usize,
    scratch_bytes: usize,
    mut owner_witness: impl FnMut(&FunctionEvaluationOwner, &mut WitnessBudget) -> Result<[u8; 32]>,
    mut source_witness: impl FnMut(&CallableSourceAuthority, &mut WitnessBudget) -> Result<[u8; 32]>,
) -> Result<[u8; 32]> {
    closed_original_graph(roots, budget, descriptors, scratch_bytes, false, false, &mut |_| {},
        Some(CallableAuthorities { owner: &mut owner_witness, source: &mut source_witness }),
        Some(FileRoots { operands: Some(operands), aliases, verify: &mut verify_file }))
}

/// Reuses paid table backing across independent mixed owner graphs. Each proof
/// starts with empty ranks and lends the File and callable authorities only for
/// that graph. The caller keeps all alias-connected roots together.
#[doc(hidden)]
pub struct ClosedRecipeWorkspace<'budget> {
    budget: &'budget mut WitnessBudget,
    registry: Registry<ReusableDescriptors>,
    index: Option<FileAliasIndex>,
    mixed: MixedAliases,
    decode_scratch: usize,
}

impl<'budget> ClosedRecipeWorkspace<'budget> {
    pub fn new(
        budget: &'budget mut WitnessBudget,
        descriptors: usize,
        aliases: usize,
        mut scratch: usize,
    ) -> Result<Self> {
        if descriptors > NODE_LIMIT {
            return Err(WitnessError::Limit);
        }
        let controls = size_of::<Self>();
        scratch = scratch.checked_sub(controls).ok_or(WitnessError::Limit)?;
        budget.charge(1, controls)?;
        let mixed = MixedAliases::reserve(descriptors, budget, &mut scratch)?;
        let index = FileAliases::reserve_index(aliases, budget, &mut scratch)?;
        let registry = Registry::<ReusableDescriptors>::new_ranked(
            budget, descriptors, scratch, &mut |_| {}, true,
        )?;
        let decode_scratch = registry.resolver.reusable_scratch();
        Ok(Self { budget, registry, index: Some(index), mixed, decode_scratch })
    }

    pub fn remaining(&self) -> (usize, usize) {
        self.budget.remaining()
    }

    #[cfg(test)]
    pub(super) fn registry_empty_for_test(&self) -> bool {
        self.index.as_ref().is_some_and(FileAliasIndex::is_empty)
            && self.mixed.frozen_definitions.is_empty()
            && self.registry.descriptors.index.len() == 0
            && self.registry.descriptors.aliases.is_empty()
            && self.registry.primary.is_empty()
            && self.registry.resolver.reusable_is_empty()
    }

    pub fn prove(
        &mut self,
        roots: &[&PublishedValueRef],
        operands: &[AuthoredFileDepset<'_>],
        verify_file: impl FnMut(&AnalysisArtifact, &mut WitnessBudget) -> Result,
        owner: impl FnMut(&FunctionEvaluationOwner, &mut WitnessBudget) -> Result<[u8; 32]>,
        source: impl FnMut(&CallableSourceAuthority, &mut WitnessBudget) -> Result<[u8; 32]>,
    ) -> Result<[u8; 32]> {
        self.prove_observed(roots, operands, verify_file, owner, source, &mut |_| {})
    }

    #[doc(hidden)]
    pub fn prove_observed(
        &mut self,
        roots: &[&PublishedValueRef],
        operands: &[AuthoredFileDepset<'_>],
        verify_file: impl FnMut(&AnalysisArtifact, &mut WitnessBudget) -> Result,
        mut owner: impl FnMut(&FunctionEvaluationOwner, &mut WitnessBudget) -> Result<[u8; 32]>,
        mut source: impl FnMut(&CallableSourceAuthority, &mut WitnessBudget) -> Result<[u8; 32]>,
        phase: &mut impl FnMut(WitnessObservation<'_>),
    ) -> Result<[u8; 32]> {
        self.prove_authorities(
            roots, operands, verify_file,
            CallableAuthorities { owner: &mut owner, source: &mut source }, phase,
        )
    }

    /// The same mixed-root graph with independently authenticated configured
    /// rule callables. All owner callbacks borrow the registry's effective
    /// remaining scratch; graph-local aliases reset even on refusal.
    #[doc(hidden)]
    pub fn prove_observed_with_configured_callables(
        &mut self,
        roots: &[&PublishedValueRef],
        operands: &[AuthoredFileDepset<'_>],
        verify_file: impl FnMut(&AnalysisArtifact, &mut WitnessBudget) -> Result,
        owner: impl FnMut(&FunctionEvaluationOwner, &mut WitnessBudget, usize) -> Result<[u8; 32]>,
        mut source: impl FnMut(&CallableSourceAuthority, &mut WitnessBudget) -> Result<[u8; 32]>,
        phase: &mut impl FnMut(WitnessObservation<'_>),
    ) -> Result<[u8; 32]> {
        let mut owner = ConfiguredCallableOwners(owner);
        self.prove_authorities(
            roots, operands, verify_file,
            CallableAuthorities { owner: &mut owner, source: &mut source }, phase,
        )
    }

    fn prove_authorities(
        &mut self,
        roots: &[&PublishedValueRef],
        operands: &[AuthoredFileDepset<'_>],
        mut verify_file: impl FnMut(&AnalysisArtifact, &mut WitnessBudget) -> Result,
        authorities: CallableAuthorities<'_>,
        phase: &mut impl FnMut(WitnessObservation<'_>),
    ) -> Result<[u8; 32]> {
        let index = self.index.take().ok_or(WitnessError::Invalid)?;
        let mut aliases = FileAliases::from_index(index, &mut verify_file);
        let mut walk = Walk {
            locate_roots: None,
            phase,
            mixed: Some(MixedAliases {
                frozen_definitions: std::mem::take(&mut self.mixed.frozen_definitions),
            }),
            callables: Some(authorities),
        };
        let result = (|| {
            self.budget.charge(roots.len(), 0)?;
            write_graph_body(
                roots, self.budget, &mut self.registry, &mut walk,
                Some((Some(operands), &mut aliases)),
            )
        })();

        // Reset all graph-local ordinals even if verification or writing refused.
        // No consumed work or proof bytes are credited back to the caller.
        self.index = Some(aliases.retire());
        self.mixed = walk.mixed.take().expect("mixed recipe workspace");
        self.mixed.frozen_definitions.clear();
        self.registry.descriptors.index.truncate(0);
        self.registry.descriptors.aliases.clear();
        self.registry.primary.clear();
        self.registry.resolver.reset_reusable(self.budget.remaining().0, self.decode_scratch);
        result
    }
}

/// Prove sealed roots that contain File depsets. The caller authorizes each
/// distinct File definition for this publication scope. No native operands or
/// callable owners are admitted, and no action input role is established.
#[doc(hidden)]
pub fn observe_closed_original_graph_with_sealed_file_depsets(
    roots: &[&PublishedValueRef],
    budget: &mut WitnessBudget,
    descriptors: usize,
    aliases: usize,
    scratch_bytes: usize,
    mut verify_file: impl FnMut(&AnalysisArtifact, &mut WitnessBudget) -> Result,
    phase: &mut impl FnMut(WitnessObservation<'_>),
) -> Result<[u8; 32]> {
    closed_original_graph(
        roots, budget, descriptors, scratch_bytes, false, false, phase, None,
        Some(FileRoots { operands: None, aliases, verify: &mut verify_file }),
    )
}

/// The sealed File proof with length-prefixed canonical configuration
/// commitments in its own wire domain. All File authority is still required.
#[doc(hidden)]
pub fn observe_compact_closed_original_graph_with_sealed_file_depsets(
    roots: &[&PublishedValueRef],
    budget: &mut WitnessBudget,
    descriptors: usize,
    aliases: usize,
    scratch_bytes: usize,
    mut verify_file: impl FnMut(&AnalysisArtifact, &mut WitnessBudget) -> Result,
    phase: &mut impl FnMut(WitnessObservation<'_>),
) -> Result<[u8; 32]> {
    let mut authority = CompactSealedFileAuthority::new(&mut verify_file);
    closed_original_graph(
        roots, budget, descriptors, scratch_bytes, false, false, phase, None,
        Some(FileRoots { operands: None, aliases, verify: &mut authority }),
    )
}

/// Prove a compact sealed File graph and its exact BzlLoad callable bodies
/// in one guarded alias registry. Both authorities must authenticate their
/// inputs under the same witness allowance.
#[doc(hidden)]
pub fn observe_compact_sealed_file_graph_with_bzl_callables(
    roots: &[&PublishedValueRef],
    budget: &mut WitnessBudget,
    descriptors: usize,
    aliases: usize,
    scratch_bytes: usize,
    mut verify_file: impl FnMut(&AnalysisArtifact, &mut WitnessBudget) -> Result,
    mut owner: impl FnMut(&FunctionEvaluationOwner, &mut WitnessBudget) -> Result<[u8; 32]>,
    mut source: impl FnMut(&CallableSourceAuthority, &mut WitnessBudget) -> Result<[u8; 32]>,
    phase: &mut impl FnMut(WitnessObservation<'_>),
) -> Result<[u8; 32]> {
    let mut authority = CompactSealedFileAuthority::new(&mut verify_file);
    closed_original_graph(
        roots, budget, descriptors, scratch_bytes, false, false, phase,
        Some(CallableAuthorities { owner: &mut owner, source: &mut source }),
        Some(FileRoots { operands: None, aliases, verify: &mut authority }),
    )
}

/// The same compact File and Bzl callable graph, with independently
/// authenticated configured-rule local Def owners admitted by this caller.
/// The owner callback must return a complete portable witness of the actual
/// owner. Only the original registry's currently free scratch may be used;
/// owner proof effects are provisional until all bodies and aliases agree.
#[doc(hidden)]
pub fn observe_compact_sealed_file_graph_with_configured_callables(
    roots: &[&PublishedValueRef],
    budget: &mut WitnessBudget,
    descriptors: usize,
    aliases: usize,
    scratch_bytes: usize,
    mut verify_file: impl FnMut(&AnalysisArtifact, &mut WitnessBudget) -> Result,
    owner: impl FnMut(&FunctionEvaluationOwner, &mut WitnessBudget, usize) -> Result<[u8; 32]>,
    mut source: impl FnMut(&CallableSourceAuthority, &mut WitnessBudget) -> Result<[u8; 32]>,
    phase: &mut impl FnMut(WitnessObservation<'_>),
) -> Result<[u8; 32]> {
    let mut authority = CompactSealedFileAuthority::new(&mut verify_file);
    let mut owner = ConfiguredCallableOwners(owner);
    closed_original_graph(
        roots, budget, descriptors, scratch_bytes, false, false, phase,
        Some(CallableAuthorities { owner: &mut owner, source: &mut source }),
        Some(FileRoots { operands: None, aliases, verify: &mut authority }),
    )
}

/// Run the ordinary closed graph writer and observe its first refused body.
#[doc(hidden)]
pub fn observe_closed_original_graph_witness(
    roots: &[&PublishedValueRef],
    budget: &mut WitnessBudget,
    descriptors: usize,
    scratch_bytes: usize,
    phase: &mut impl FnMut(WitnessObservation<'_>),
) -> Result<[u8; 32]> {
    closed_original_graph_witness_at(roots, budget, descriptors, scratch_bytes, false, false, phase)
}

pub(crate) fn closed_original_graph_witness_at(
    roots: &[&PublishedValueRef],
    budget: &mut WitnessBudget,
    descriptors: usize,
    scratch_bytes: usize,
    locate_refusal: bool,
    progressive: bool,
    phase: &mut impl FnMut(WitnessObservation<'_>),
) -> Result<[u8; 32]> {
    closed_original_graph(
        roots, budget, descriptors, scratch_bytes, locate_refusal, progressive, phase, None, None,
    )
}

fn closed_original_graph(
    roots: &[&PublishedValueRef],
    budget: &mut WitnessBudget,
    descriptors: usize,
    scratch_bytes: usize,
    locate_refusal: bool,
    progressive: bool,
    phase: &mut impl FnMut(WitnessObservation<'_>),
    callables: Option<CallableAuthorities<'_>>,
    file_roots: Option<FileRoots<'_>>,
) -> Result<[u8; 32]> {
    phase(WitnessObservation::Phase(
        "original_registry",
        budget.remaining(),
    ));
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
    // Originated native File leaves can reference independently retained arenas.
    let descriptors = if file_roots.as_ref().is_some_and(|roots| roots.operands.is_some()) {
        descriptors
    } else {
        descriptors.min(reachable)
    };
    let packed = prefer_packed_descriptors(descriptors);
    if progressive && callables.is_none() && file_roots.is_none() {
        let descriptor_work = if packed {
            PackedDescriptors::quote(descriptors)
        } else {
            WideDescriptors::quote(descriptors)
        }.ok_or(WitnessError::Limit)?.0;
        let ordinal_work = ClosedWitnessOccurrences::ordinal_index_quote(descriptors)
            .ok_or(WitnessError::Limit)?.0;
        // The eager lane keeps its prior capacity and cost whenever it can
        // pass both initialization debits. Choose a lane before any allocation.
        if descriptor_work.saturating_add(ordinal_work).saturating_add(1) > budget.remaining().0 {
            return write_graph::<ProgressiveDescriptors>(
                roots, budget, descriptors, scratch_bytes, locate_refusal, phase, None, None,
            );
        }
    }
    if packed {
        write_graph::<PackedDescriptors>(roots, budget, descriptors, scratch_bytes, locate_refusal, phase, callables, file_roots)
    } else {
        write_graph::<WideDescriptors>(roots, budget, descriptors, scratch_bytes, locate_refusal, phase, callables, file_roots)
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
    locate_refusal: bool,
    phase: &mut impl FnMut(WitnessObservation<'_>),
    callables: Option<CallableAuthorities<'_>>,
    file_roots: Option<FileRoots<'_>>,
) -> Result<[u8; 32]> {
    let mixed = if callables.is_some() {
        Some(MixedAliases::reserve(descriptors, budget, &mut scratch_bytes)?)
    } else {
        None
    };
    let mut walk = Walk { locate_roots: locate_refusal.then_some(roots), phase, mixed, callables };
    let mut files = match file_roots {
        Some(roots) => {
            roots.verify.reserve(budget, &mut scratch_bytes)?;
            Some((roots.operands, FileAliases::new(roots.aliases, budget, &mut scratch_bytes, roots.verify)?))
        }
        None => None,
    };
    let mut registry = D::registry(budget, descriptors, scratch_bytes, walk.phase)?;
    (walk.phase)(WitnessObservation::Phase(
        "original_body",
        budget.remaining(),
    ));
    write_graph_body(
        roots, budget, &mut registry, &mut walk,
        files.as_mut().map(|(roots, aliases)| (*roots, aliases)),
    )
}

fn write_graph_body<D: DescriptorIndex>(
    roots: &[&PublishedValueRef],
    budget: &mut WitnessBudget,
    registry: &mut Registry<D>,
    walk: &mut Walk<'_, '_, '_>,
    mut files: Option<(Option<&[AuthoredFileDepset<'_>]>, &mut FileAliases<'_>)>,
) -> Result<[u8; 32]> {
    let domain: &[u8] = match &files {
        Some((Some(_), _)) if walk.callables.as_ref().is_some_and(|authorities|
            authorities.owner.allows_configured_rule()) =>
                b"slug-closed-original-file-depsets-configured-callables-v1",
        Some((Some(_), _)) => b"slug-closed-original-file-depsets-v1",
        Some((None, _)) if walk.callables.is_some() => b"slug-compact-sealed-file-graph-bzl-callables-v1",
        Some((None, files)) => files.sealed_domain(),
        None if walk.mixed.is_some() => b"slug-closed-original-bzl-callables-v1",
        None => b"slug-closed-original-graph-v1",
    };
    let mut wire = WitnessWriter::new(budget, domain)?;
    wire.count(roots.len())?;
    for &root in roots {
        let ordinal = registry.ordinal(wire.budget(), root, walk.locate_roots, walk.phase, walk.mixed.as_mut())?;
        wire.count(ordinal as usize)?;
    }
    if let Some((Some(roots), aliases)) = &mut files {
        registry.write_file_depset_roots(&mut wire, roots, aliases, walk)?;
    }
    let mut next = 0;
    while next < registry.primary.len() {
        // All body edges name first-encounter ordinals. Graph depth never
        // becomes call-stack depth or writer nesting depth.
        let root = observe_body_refusal(
            registry.primary(next), walk.phase, next, "body_header",
        )?.clone();
        observe_body_refusal(wire.tag(0), walk.phase, next, "body_header")?;
        registry.write_body(
            &mut wire, &root, next, walk, files.as_mut().map(|(_, aliases)| &mut **aliases),
        )?;
        next += 1;
    }
    wire.tag(1)?;
    registry.validate_alternates(
        wire.budget(),
        walk,
        files.as_ref().map(|(_, aliases)| &**aliases),
    )?;
    Ok(wire.finish())
}

// Insert only after the corresponding frozen original has a paid ordinal.
// Both layouts expose descriptor rows in first encounter order.
trait DescriptorIndex: Sized {
    fn registry(
        budget: &mut WitnessBudget,
        limit: usize,
        scratch: usize,
        phase: &mut dyn FnMut(WitnessObservation<'_>),
    ) -> Result<Registry<Self>> {
        Registry::new(budget, limit, scratch, phase)
    }

    fn logical_limit(&self, reserved: usize) -> usize {
        reserved
    }

    fn quote(count: usize) -> Option<(usize, usize)>;

    fn allocate(count: usize, budget: &mut WitnessBudget) -> Result<Self>;

    fn ordinal(
        &mut self,
        key: Hashed<PublishedValueIdentity>,
        limit: usize,
        budget: &mut WitnessBudget,
        identify: impl FnOnce(&mut WitnessBudget, Option<&mut ProgressiveScratch>) -> Result<u32>,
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
        identify: impl FnOnce(&mut WitnessBudget, Option<&mut ProgressiveScratch>) -> Result<u32>,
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
        let alias = identify(budget, None)?;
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

impl<const REUSE: bool> DescriptorIndex for PackedDescriptorRows<REUSE> {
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
        identify: impl FnOnce(&mut WitnessBudget, Option<&mut ProgressiveScratch>) -> Result<u32>,
    ) -> Result<(u32, Option<usize>)> {
        match self.index.entry(key, || budget.charge(1, 0))? {
            Entry::Found(position) => Ok((self.aliases[position], None)),
            Entry::Vacant(entry) => {
                if self.aliases.len() == limit {
                    return Err(WitnessError::Limit);
                }
                let alias = identify(budget, None)?;
                // Pay the ordered entry, its alias and any later reverse removal.
                let position = entry
                    .insert(|| budget.charge(2 + usize::from(REUSE), 0))?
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

impl DescriptorIndex for ProgressiveDescriptors {
    fn registry(
        budget: &mut WitnessBudget,
        limit: usize,
        scratch: usize,
        _phase: &mut dyn FnMut(WitnessObservation<'_>),
    ) -> Result<Registry<Self>> {
        let controls = size_of::<Registry<Self>>();
        let free = scratch.checked_sub(controls).ok_or(WitnessError::Limit)?;
        budget.charge(1, controls)?;
        Ok(Registry {
            descriptors: Self {
                rows: WideDescriptors::new(),
                row_bytes: 0,
                limit,
                scratch: ProgressiveScratch { free, ordinal_bytes: 0 },
            },
            primary: Vec::new(),
            resolver: ClosedWitnessOccurrences::new_progressive(limit, budget.remaining().0, free)
                .map_err(original_error)?,
        })
    }

    fn logical_limit(&self, _reserved: usize) -> usize {
        self.limit
    }

    fn quote(_count: usize) -> Option<(usize, usize)> {
        None
    }

    fn allocate(_count: usize, _budget: &mut WitnessBudget) -> Result<Self> {
        Err(WitnessError::Invalid)
    }

    fn ordinal(
        &mut self,
        key: Hashed<PublishedValueIdentity>,
        limit: usize,
        budget: &mut WitnessBudget,
        identify: impl FnOnce(&mut WitnessBudget, Option<&mut ProgressiveScratch>) -> Result<u32>,
    ) -> Result<(u32, Option<usize>)> {
        if let Some(prior) = self.rows.get_hashed_bounded(
            key.hash(), |candidate| Ok(candidate == key.key()),
            |work, _| budget.charge(work, 0),
        ).map_err(map_error)? {
            return Ok((*prior, None));
        }
        let position = self.rows.len();
        if position == limit {
            return Err(WitnessError::Limit);
        }
        let alias = identify(budget, Some(&mut self.scratch))?;
        append_progressive(
            &mut self.rows, key, alias, budget, &mut self.scratch.free, &mut self.row_bytes,
        )?;
        Ok((alias, Some(position)))
    }

    fn row(&self, position: usize) -> Option<(&PublishedValueIdentity, u32)> {
        self.rows.row(position)
    }
}

/// This append charges the whole replacement while the old backing is live.
/// The preimage debit stays spent on both success and failure. Only physical
/// scratch becomes free when the old or unpublished replacement retires.
pub(in crate::published_value) fn append_progressive<K: Dupe, V: Dupe>(
    map: &mut SmallMap<K, V>,
    key: Hashed<K>,
    value: V,
    budget: &mut WitnessBudget,
    free: &mut usize,
    backing: &mut usize,
) -> Result {
    let mut replacement = 0usize;
    let result = map.try_insert_unique_hashed_bounded(key, value, |work, bytes| {
        let left = free.checked_sub(bytes).ok_or(WitnessError::Limit)?;
        budget.charge(work, bytes)?;
        *free = left;
        replacement += bytes;
        Ok(())
    }).map_err(map_error);
    if replacement != 0 {
        if result.is_ok() {
            // Refund the exact earlier debit, which can be smaller than a
            // retained-storage upper bound derived from current index capacity.
            *free += *backing;
            *backing = replacement;
        } else {
            *free += replacement;
        }
    }
    result
}

fn reserve_progressive_primary(
    primary: &mut Vec<u32>,
    limit: usize,
    budget: &mut WitnessBudget,
    free: &mut usize,
) -> Result {
    let old = primary.capacity();
    if primary.len() < old {
        return Ok(());
    }
    let capacity = old.saturating_mul(2).max(1).min(limit);
    if capacity <= old {
        return Err(WitnessError::Limit);
    }
    let bytes = capacity * size_of::<u32>();
    let remaining = free.checked_sub(bytes).ok_or(WitnessError::Limit)?;
    budget.charge(primary.len(), bytes)?;
    primary.try_reserve_exact(capacity - primary.len()).map_err(|_| WitnessError::Limit)?;
    if primary.capacity() != capacity {
        return Err(WitnessError::Limit);
    }
    *free = remaining + old * size_of::<u32>();
    Ok(())
}

#[test]
fn progressive_append_admits_overlap_before_replacing_backing() {
    let mut map = SmallMap::new();
    let mut backing = 0;
    let mut first_free = 1024;
    append_progressive(
        &mut map, Hashed::new(7u32), (), &mut WitnessBudget::new(64, 1024),
        &mut first_free, &mut backing,
    ).unwrap();
    let old = backing;
    let new = SmallMap::<u32, ()>::storage_bytes_for_capacity(2).unwrap();
    let mut budget = WitnessBudget::new(64, new);
    let mut short = new - 1;
    assert_eq!(
        append_progressive(&mut map, Hashed::new(11), (), &mut budget, &mut short, &mut backing),
        Err(WitnessError::Limit),
    );
    assert_eq!(short, new - 1);
    assert_eq!(map.get_index(0), Some((&7, &())));
    assert_eq!(map.len(), 1);
    assert!(budget.remaining().0 < 64);
    assert_eq!(budget.remaining().1, new);

    let mut exact = new;
    append_progressive(&mut map, Hashed::new(11), (), &mut budget, &mut exact, &mut backing).unwrap();
    assert_eq!((exact, backing), (old, new));
    assert_eq!(budget.remaining().1, 0);
    assert_eq!(map.get_index(0), Some((&7, &())));
    assert_eq!(map.get_index(1), Some((&11, &())));
    drop(map);

    let mut indexed = SmallMap::new();
    let mut backing = 0;
    let mut free = 64 << 10;
    let mut budget = WitnessBudget::new(1 << 16, 64 << 10);
    for value in 0..64u32 {
        append_progressive(
            &mut indexed, Hashed::new(value), (), &mut budget, &mut free, &mut backing,
        ).unwrap();
    }
    let old = SmallMap::<u32, ()>::storage_bytes_for_capacity(64).unwrap();
    assert_eq!((indexed.len(), backing, free), (64, old, (64 << 10) - old));
    assert!(indexed.retained_storage_bytes_upper_bound().unwrap() > old);

    let (init, new) = SmallMap::<u32, ()>::fresh_reservation_quote(128).unwrap();
    let mut short = new - 1;
    let mut budget = WitnessBudget::new(1 << 16, new);
    assert_eq!(
        append_progressive(
            &mut indexed, Hashed::new(64), (), &mut budget, &mut short, &mut backing,
        ),
        Err(WitnessError::Limit),
    );
    assert_eq!((short, backing, indexed.len()), (new - 1, old, 64));

    let mut budget = WitnessBudget::new(1 + 64 + init, new);
    let mut exact = new;
    assert_eq!(
        append_progressive(
            &mut indexed, Hashed::new(64), (), &mut budget, &mut exact, &mut backing,
        ),
        Err(WitnessError::Limit),
    );
    assert_eq!((exact, backing, indexed.len()), (new, old, 64));
    assert_eq!(budget.remaining(), (0, 0));

    append_progressive(
        &mut indexed, Hashed::new(64), (), &mut WitnessBudget::new(1 << 16, new),
        &mut exact, &mut backing,
    ).unwrap();
    assert_eq!((exact, backing, indexed.len()), (old, new, 65));
    assert_eq!(indexed.get_index(63), Some((&63, &())));
    assert_eq!(indexed.get_index(64), Some((&64, &())));
}

impl<D: DescriptorIndex> Registry<D> {
    fn new(
        budget: &mut WitnessBudget,
        count: usize,
        scratch: usize,
        phase: &mut dyn FnMut(WitnessObservation<'_>),
    ) -> Result<Self> {
        Self::new_ranked(budget, count, scratch, phase, false)
    }

    fn new_ranked(
        budget: &mut WitnessBudget,
        count: usize,
        scratch: usize,
        phase: &mut dyn FnMut(WitnessObservation<'_>),
        reusable: bool,
    ) -> Result<Self> {
        let graph = D::quote(count)
            .and_then(|(_, bytes)| bytes.checked_add(count.checked_mul(size_of::<u32>())?))
            .and_then(|bytes| bytes.checked_add(size_of::<Self>()))
            .ok_or(WitnessError::Limit)?;
        let (init_work, resolver_bytes) = if reusable {
            ClosedWitnessOccurrences::reusable_ordinal_quote(count)
        } else {
            ClosedWitnessOccurrences::ordinal_index_quote(count)
        }.ok_or(WitnessError::Limit)?;
        let storage = graph.checked_add(resolver_bytes).ok_or(WitnessError::Limit)?;
        let (work, bytes) = budget.remaining();
        if storage > scratch {
            phase(WitnessObservation::OriginalRefusal(OriginalChargeRefusal {
                site: "registry_scratch",
                available: [work, scratch],
                requested: [0, storage],
                prefix_progress: None,
            }));
            return Err(WitnessError::Limit);
        }
        let initialization = init_work.checked_add(1).ok_or(WitnessError::Limit)?;
        budget.charge(initialization, storage).inspect_err(|_| {
            phase(WitnessObservation::OriginalRefusal(OriginalChargeRefusal {
                site: "registry_init",
                available: [work, bytes],
                requested: [initialization, storage],
                prefix_progress: None,
            }));
        })?;
        let work = budget.remaining().0;
        let resolver = if reusable {
            ClosedWitnessOccurrences::new_reusable(count, work, scratch - graph)
        } else {
            ClosedWitnessOccurrences::new(count, work, scratch - graph)
        }.map_err(original_error)?;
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
        locate_roots: Option<&[&PublishedValueRef]>,
        phase: &mut dyn FnMut(WitnessObservation<'_>),
        mixed: Option<&mut MixedAliases>,
    ) -> Result<u32> {
        budget.charge(1, 0)?;
        let primary = &mut self.primary;
        let resolver = &mut self.resolver;
        let limit = self.descriptors.logical_limit(primary.capacity());
        let (alias, position) = self.descriptors.ordinal(
            Hashed::new(original.identity()),
            limit,
            budget,
            |budget, mut progressive| {
                if mixed.is_some() && original.original_slot().is_none() {
                    // This descriptor-index miss identifies the exact synthetic
                    // node without consuming a frozen rank.
                    return u32::try_from(primary.len()).map_err(|_| WitnessError::Limit);
                }
                let mut observe = |event: WitnessObservation<'_>| {
                    if let Some(roots) = locate_roots
                        && let WitnessObservation::OriginalRefusal(refusal) = event
                        && refusal.prefix_progress.is_some()
                    {
                        let located = locator::OriginalLocator::find(roots, original, 4096);
                        let locator = located.as_ref().and_then(|path| {
                            let PublishedNode::Provider(provider) =
                                roots.get(usize::from(path.mixed_root))?.node()
                            else {
                                return None;
                            };
                            Some((path, provider.identity.as_ref()))
                        });
                        phase(WitnessObservation::OriginalLocator(locator));
                    }
                    phase(event);
                };
                let occurrence = if let Some(scratch) = progressive.as_mut() {
                    resolver.identify_progressive(
                        original, budget, scratch.free, &mut scratch.ordinal_bytes, &mut observe,
                    )
                } else {
                    let (work, bytes) = budget.remaining();
                    let (occurrence, [work, bytes]) =
                        resolver.identify(original, work, bytes, &mut observe);
                    budget.charge(work, bytes)?;
                    occurrence.map_err(original_error).map(|ordinal| (ordinal, 0))
                }?;
                let alias = occurrence.0.ok_or(WitnessError::Unsupported)?.ordinal();
                if let Some(mixed) = mixed {
                    return mixed.definition(alias, primary.len(), budget);
                }
                if alias as usize > primary.len() {
                    return Err(WitnessError::Invalid);
                }
                if let Some(scratch) = progressive {
                    scratch.free -= occurrence.1;
                    if alias as usize == primary.len() {
                        reserve_progressive_primary(primary, limit, budget, &mut scratch.free)?;
                    }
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
        definition: usize,
        walk: &mut Walk<'_, '_, '_>,
        mut files: Option<&mut FileAliases<'_>>,
    ) -> Result {
        if let Some(files) = files.as_deref_mut()
            && let PublishedNode::Depset(set) = original.node()
        {
            let result = self.write_sealed_file_depset(wire, original, files, walk);
            let kind = match set.element_type {
                crate::AnalysisValueType::String => "depset_string",
                crate::AnalysisValueType::Artifact => "depset_file",
                _ => "depset",
            };
            return observe_body_refusal(result, walk.phase, definition, kind);
        }
        if walk.callables.is_some() && callable_body(original) {
            let kind = Cell::new("callable");
            let result = self.write_callable(wire, original, walk, None, &kind);
            return observe_body_refusal(result, walk.phase, definition, kind.get());
        }
        let kind = unsupported_body_kind(original);
        let body = observe_body_refusal(
            body_with_file_authority(original, files.as_deref()), walk.phase, definition, kind,
        )?;
        let kind = if matches!(&body, Body::File(_)) { "file_writer" } else { kind };
        let result = (|| match body {
            Body::Scalar(tag, text) => {
                wire.tag(tag)?;
                if let Some(text) = text {
                    wire.text(text)?;
                }
                Ok(())
            }
            Body::Integer(integer) => {
                wire.tag(10)?;
                wire.tag(u8::from(integer.is_negative()))?;
                wire.bytes(integer.magnitude())
            }
            Body::Label(label) => {
                wire.tag(8)?;
                wire.label(label)
            }
            Body::Dictionary(edges) => {
                wire.tag(9)?;
                wire.count(edges.len() / 2)?;
                self.write_links(wire, original, edges, walk)
            }
            Body::Struct { names, edges } => {
                write_struct_fields(wire, names)?;
                wire.count(edges.len())?;
                self.write_links(wire, original, edges, walk)
            }
            Body::File(artifact) => {
                wire.tag(7)?;
                if let Some(files) = files {
                    files.write_file(wire, artifact)
                } else {
                    write_file_artifact(wire, artifact, |writer, bytes, _| writer.bytes(bytes))
                }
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
                self.write_links(wire, original, edges, walk)
            }
        })();
        observe_body_refusal(result, walk.phase, definition, kind)
    }

    fn write_links(
        &mut self,
        wire: &mut WitnessWriter<'_>,
        original: &PublishedValueRef,
        edges: PublishedEdges<'_>,
        walk: &mut Walk<'_, '_, '_>,
    ) -> Result {
        for edge in edges.iter() {
            let child = original.arena().resolve(edge).map_err(original_error)?;
            let alias = self.ordinal(
                wire.budget(), &child, walk.locate_roots, walk.phase, walk.mixed.as_mut(),
            )?;
            wire.count(alias as usize)?;
        }
        Ok(())
    }

    fn write_callable(
        &mut self,
        wire: &mut WitnessWriter<'_>,
        original: &PublishedValueRef,
        walk: &mut Walk<'_, '_, '_>,
        sealed_definitions: Option<usize>,
        kind: &Cell<&'static str>,
    ) -> Result {
        let CallableAuthorities { owner, source } =
            walk.callables.as_mut().ok_or(WitnessError::Unsupported)?;
        let alternate = sealed_definitions.is_some();
        let configured = owner.allows_configured_rule()
            && matches!(original.node(), PublishedNode::Function(function)
                if function.symbol.owner().domain() == FunctionOwnerDomain::ConfiguredRule);
        let scratch = self.resolver.reusable_scratch();
        let prove_owner = |value: &FunctionEvaluationOwner, budget: &mut WitnessBudget| {
            owner.prove(value, budget, scratch).inspect_err(|_| {
                kind.set(if alternate { "alternate_callable_owner" } else { "callable_owner" });
            })
        };
        let prove_source = |value: &CallableSourceAuthority, budget: &mut WitnessBudget| {
            source(value, budget).inspect_err(|_| {
                kind.set(if alternate { "alternate_callable_source" } else { "callable_source" });
            })
        };
        let mut ordinal = |child: &PublishedValueRef, budget: &mut WitnessBudget| {
            let alias = self.ordinal(budget, child, walk.locate_roots, walk.phase, walk.mixed.as_mut())
                .inspect_err(|_| {
                    kind.set(match (alternate, child.original_slot().is_some()) {
                        (false, true) => "callable_child_frozen",
                        (false, false) => "callable_child_synthetic",
                        (true, true) => "alternate_callable_child_frozen",
                        (true, false) => "alternate_callable_child_synthetic",
                    });
                })?;
            require(sealed_definitions.is_none_or(|count| count == self.primary.len()))?;
            Ok(alias)
        };
        let result = if configured {
            write_configured_callable_definition(wire, original, prove_owner, prove_source, &mut ordinal)
        } else {
            write_bzl_callable_definition(wire, original, prove_owner, prove_source, &mut ordinal)
        };
        if result == Err(WitnessError::Unsupported)
            && matches!(kind.get(), "callable" | "alternate_callable")
            && let PublishedNode::Function(function) = original.node()
        {
            // The codec already rejected this owner domain, before any owner
            // or source authority callback. Preserve its exact refusal.
            match (alternate, function.symbol.owner().domain()) {
                (false, FunctionOwnerDomain::ConfiguredRule) => kind.set("callable_configured_rule"),
                (false, FunctionOwnerDomain::ConfiguredAspect) => kind.set("callable_configured_aspect"),
                (true, FunctionOwnerDomain::ConfiguredRule) => kind.set("alternate_callable_configured_rule"),
                (true, FunctionOwnerDomain::ConfiguredAspect) => kind.set("alternate_callable_configured_aspect"),
                (_, FunctionOwnerDomain::BzlLoad) => {}
            }
        }
        result
    }

    fn callable_digest(
        &mut self,
        budget: &mut WitnessBudget,
        original: &PublishedValueRef,
        walk: &mut Walk<'_, '_, '_>,
        definitions: usize,
        kind: &Cell<&'static str>,
    ) -> Result<[u8; 32]> {
        let mut wire = WitnessWriter::new(budget, b"slug-bzl-callable-alternate-body-v1")?;
        self.write_callable(&mut wire, original, walk, Some(definitions), kind)?;
        Ok(wire.finish())
    }

    fn validate_alternates(
        &mut self,
        budget: &mut WitnessBudget,
        walk: &mut Walk<'_, '_, '_>,
        files: Option<&FileAliases<'_>>,
    ) -> Result {
        let rust_crates = files.is_some_and(|files| files.rust_crates);
        let definitions = self.primary.len();
        let mut next = 0;
        while let Some((candidate, alias)) = self.descriptors.row(next) {
            let definition = alias as usize;
            observe_body_refusal(budget.charge(1, 0), walk.phase, definition, "alternate_validation")?;
            let first = observe_body_refusal(
                self.primary(definition), walk.phase, definition, "alternate_validation",
            )?;
            if !first.same_original(candidate.value()) {
                let (first, candidate) = (first.clone(), candidate.value().clone());
                let kind = Cell::new("alternate_body");
                let result = (|| {
                    if files.is_some() && (matches!(first.node(), PublishedNode::Depset(_))
                        || matches!(candidate.node(), PublishedNode::Depset(_)))
                    {
                        kind.set("alternate_depset");
                        return self.compare_sealed_file_depsets(
                            budget, &first, &candidate, walk, definitions, rust_crates,
                        );
                    }
                    if walk.callables.is_some() && (callable_body(&first) || callable_body(&candidate)) {
                        kind.set("alternate_callable");
                        require(callable_body(&first) && callable_body(&candidate))?;
                        let left = self.callable_digest(budget, &first, walk, definitions, &kind)?;
                        let right = self.callable_digest(budget, &candidate, walk, definitions, &kind)?;
                        return require(left == right);
                    }
                    match (
                        body_with_file_authority(&first, files)?,
                        body_with_file_authority(&candidate, files)?,
                    ) {
                        (Body::Scalar(left, left_text), Body::Scalar(right, right_text)) => {
                            require(left == right)?;
                            compare_optional_text(budget, left_text, right_text)?;
                        }
                        (Body::Integer(left), Body::Integer(right)) => {
                            budget.charge(1, left.magnitude().len().min(right.magnitude().len()))?;
                            require(left == right)?;
                        }
                        (Body::Label(left), Body::Label(right)) => {
                            compare_label(budget, left, right)?;
                        }
                        (Body::Dictionary(left), Body::Dictionary(right)) => {
                            self.compare_links(budget, (&first, left), (&candidate, right), walk, definitions)?;
                        }
                        (Body::Struct { names: left, edges: left_edges },
                         Body::Struct { names: right, edges: right_edges }) => {
                            require(left.len() == right.len())?;
                            for (left, right) in left.iter().zip(right.iter()) {
                                compare_text(budget, left, right)?;
                            }
                            self.compare_links(
                                budget, (&first, left_edges), (&candidate, right_edges), walk, definitions,
                            )?;
                        }
                        (Body::File(left), Body::File(right)) => {
                            kind.set("alternate_file");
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
                            self.compare_links(
                                budget, (&first, left_edges), (&candidate, right_edges), walk, definitions,
                            )?;
                        }
                        _ => return Err(WitnessError::Unsupported),
                    }
                    Ok(())
                })();
                observe_body_refusal(result, walk.phase, definition, kind.get())?;
            }
            next += 1;
        }
        Ok(())
    }

    fn compare_links(
        &mut self,
        budget: &mut WitnessBudget,
        (left, left_edges): (&PublishedValueRef, PublishedEdges<'_>),
        (right, right_edges): (&PublishedValueRef, PublishedEdges<'_>),
        walk: &mut Walk<'_, '_, '_>,
        definitions: usize,
    ) -> Result {
        require(left_edges.len() == right_edges.len())?;
        for (left_edge, right_edge) in left_edges.iter().zip(right_edges.iter()) {
            let left = left.arena().resolve(left_edge).map_err(original_error)?;
            let right = right.arena().resolve(right_edge).map_err(original_error)?;
            let expected = self.ordinal(budget, &left, walk.locate_roots, walk.phase, walk.mixed.as_mut())?;
            let actual = self.ordinal(budget, &right, walk.locate_roots, walk.phase, walk.mixed.as_mut())?;
            require(expected == actual && self.primary.len() == definitions)?;
        }
        Ok(())
    }
}

// The graph returns the same original error. This observer adds only the
// known definition and the already selected operation; it never reads a
// value, spends work, or retries a body to classify a refusal.
fn observe_body_refusal<T>(
    result: Result<T>,
    phase: &mut dyn FnMut(WitnessObservation<'_>),
    definition: usize,
    kind: &'static str,
) -> Result<T> {
    result.inspect_err(|_| phase(WitnessObservation::OriginalBodyRefusal { definition, kind }))
}

fn unsupported_body_kind(value: &PublishedValueRef) -> &'static str {
    match value.node() {
        PublishedNode::Native(atom) => match atom.value().kind() {
            AnalysisValueKind::Number(crate::AnalysisNumber::Integer(_)) => "integer",
            AnalysisValueKind::TemplateVariableInfo(_) => "template_variables",
            AnalysisValueKind::Artifact(_) => "file",
            _ => "native",
        },
        PublishedNode::SourceArtifact(_) => "file",
        PublishedNode::Depset(_) => "depset",
        PublishedNode::Dictionary(_) => "dictionary",
        PublishedNode::Provider(_) => "provider",
        PublishedNode::Struct { .. } => "struct",
        PublishedNode::Function(_) | PublishedNode::Intrinsic(_) | PublishedNode::Code(_) => "callable",
        PublishedNode::Leaf(_) => "leaf",
        _ => "other",
    }
}

fn callable_body(value: &PublishedValueRef) -> bool {
    matches!(value.node(), PublishedNode::Function(_) | PublishedNode::Intrinsic(_)
        | PublishedNode::Code(_) | PublishedNode::Struct { .. } | PublishedNode::Cell { .. }
        | PublishedNode::Tuple(_))
}

enum Body<'a> {
    Scalar(u8, Option<&'a str>),
    Integer(&'a AnalysisInteger),
    File(&'a AnalysisArtifact),
    Label(&'a slug_identity_v2::CanonicalLabel),
    Dictionary(PublishedEdges<'a>),
    Struct {
        names: &'a [CompactString],
        edges: PublishedEdges<'a>,
    },
    Children {
        provider: Option<&'a PublishedProvider>,
        edges: PublishedEdges<'a>,
    },
}

fn body(value: &PublishedValueRef) -> Result<Body<'_>> {
    body_with_file_authority(value, None)
}

fn body_with_file_authority<'a>(
    value: &'a PublishedValueRef,
    files: Option<&FileAliases<'_>>,
) -> Result<Body<'a>> {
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
        PublishedNode::Native(atom) => {
            let value = atom.value();
            return match (value.original_origin(), value.kind()) {
                (None, AnalysisValueKind::Number(AnalysisNumber::Integer(integer))) => {
                    Ok(Body::Integer(integer))
                }
                (None, AnalysisValueKind::Label(label))
                    if files.is_some_and(|files| files.rust_crates) =>
                {
                    Ok(Body::Label(label))
                }
                _ => file_body(value),
            };
        }
        PublishedNode::Dictionary(range) if files.is_some_and(FileAliases::permits_dictionary) => {
            let edges = value.arena().edges(*range).map_err(original_error)?;
            require(edges.len() % 2 == 0)?;
            return Ok(Body::Dictionary(edges));
        }
        PublishedNode::Struct { names, values } if files.is_some_and(FileAliases::permits_struct) => {
            let edges = value.arena().edges(*values).map_err(original_error)?;
            if names.len() != edges.len() {
                return Err(WitnessError::Invalid);
            }
            return Ok(Body::Struct { names, edges });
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

fn file_body(value: &AnalysisValue) -> Result<Body<'_>> {
    match value.kind() {
        AnalysisValueKind::Artifact(artifact) if value.original_origin().is_none() => {
            Ok(Body::File(artifact))
        }
        _ => Err(WitnessError::Unsupported),
    }
}

fn compare_label(
    budget: &mut WitnessBudget,
    left: &slug_identity_v2::CanonicalLabel,
    right: &slug_identity_v2::CanonicalLabel,
) -> Result {
    budget.charge(1, label_bytes(left).min(label_bytes(right)))?;
    require(left == right)
}

fn label_bytes(label: &slug_identity_v2::CanonicalLabel) -> usize {
    label.package().repo().as_str().len()
        + label.package().package().as_str().len()
        + label.target().as_str().len()
        + label.mapping_id().map_or(0, |id| id.as_str().len())
}

fn compare_file_artifacts(
    budget: &mut WitnessBudget,
    left: &AnalysisArtifact,
    right: &AnalysisArtifact,
) -> Result {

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

pub(super) mod locator {
    use super::*;
    use crate::published_value::PublishedEdge;

    const MAX_STEPS: usize = 24;
    const MAX_VISITS: usize = 4096;
    const PROVIDER_EDGE: u32 = 1 << 31;

    /// An observation coordinate for an unchanged replay. It carries no ownership.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub struct OriginalLocator {
        pub mixed_root: u16,
        pub row: u32,
        pub original_slot: u32,
        pub imports: u8,
        count: u8,
        steps: [u32; MAX_STEPS],
    }

    impl OriginalLocator {
        pub(crate) fn find(
            roots: &[&PublishedValueRef],
            requested: &PublishedValueRef,
            visits: usize,
        ) -> Option<Self> {
            let mut visits = visits.min(MAX_VISITS);
            let row = u32::try_from(requested.node_id().index()).ok()?;
            let original_slot = u32::try_from(requested.original_slot()?.index()).ok()?;
            for (mixed_root, root) in roots.iter().enumerate() {
                if visits == 0 {
                    break;
                }
                let mut steps = [0; MAX_STEPS];
                if let Some((count, imports)) = find_below(root, requested, &mut steps, &mut visits) {
                    return Some(Self {
                        mixed_root: u16::try_from(mixed_root).ok()?,
                        row,
                        original_slot,
                        imports,
                        count,
                        steps,
                    });
                }
            }
            None
        }

        /// The caller must select the same canonical dependency and provider.
        #[cfg(test)]
        pub(crate) fn resolve(&self, root: &PublishedValueRef) -> Option<PublishedValueRef> {
            let (mut current, mut imports) = (root.clone(), 0);
            for step in self.steps.get(..usize::from(self.count))? {
                let Body::Children { provider, edges } = body(&current).ok()? else {
                    return None;
                };
                if provider.is_some() != (step & PROVIDER_EDGE != 0) {
                    return None;
                }
                let edge = edges.get((step & !PROVIDER_EDGE) as usize)?;
                imports += u8::from(matches!(edge, PublishedEdge::Imported { .. }));
                current = current.arena().resolve(edge).ok()?;
            }
            (imports == self.imports
                && current.node_id().index() == self.row as usize
                && current.original_slot()?.index() == self.original_slot as usize)
                .then_some(current)
        }

        pub fn steps(&self) -> &[u32] {
            &self.steps[..usize::from(self.count)]
        }
    }

    fn find_below(
        current: &PublishedValueRef,
        requested: &PublishedValueRef,
        steps: &mut [u32],
        visits: &mut usize,
    ) -> Option<(u8, u8)> {
        *visits = visits.checked_sub(1)?;
        if current.same_original(requested) {
            return Some((0, 0));
        }
        let (step, rest) = steps.split_first_mut()?;
        let Body::Children { provider, edges } = body(current).ok()? else {
            return None;
        };
        for (index, edge) in edges.iter().enumerate() {
            if *visits == 0 {
                break;
            }
            let child = current.arena().resolve(edge).ok()?;
            if let Some((depth, imports)) = find_below(&child, requested, rest, visits) {
                let kind = if provider.is_some() { PROVIDER_EDGE } else { 0 };
                *step = kind | u32::try_from(index).ok()?;
                return Some((
                    depth + 1,
                    imports + u8::from(matches!(edge, PublishedEdge::Imported { .. })),
                ));
            }
        }
        None
    }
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
        write_graph::<WideDescriptors>(roots, &mut budget(), 128, 24 << 10, false, &mut |_| {}, None, None),
        write_graph::<PackedDescriptors>(roots, &mut budget(), 128, 24 << 10, false, &mut |_| {}, None, None),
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

#[test]
fn original_registry_distinguishes_scratch_from_atomic_initialization() {
    const ROWS: usize = 64;
    let (descriptor_work, descriptor_bytes) = WideDescriptors::quote(ROWS).unwrap();
    let (ordinal_work, ordinal_bytes) = ClosedWitnessOccurrences::ordinal_index_quote(ROWS).unwrap();
    let init = ordinal_work + 1;
    let work = init + descriptor_work;
    let bytes = descriptor_bytes + ROWS * size_of::<u32>()
        + size_of::<Registry<WideDescriptors>>() + ordinal_bytes;
    let admit = |work, preimage, scratch| {
        let mut budget = WitnessBudget::new(work, preimage);
        let mut refusal = None;
        let result = Registry::<WideDescriptors>::new(&mut budget, ROWS, scratch, &mut |event| {
            if let WitnessObservation::OriginalRefusal(row) = event {
                refusal = Some((row.site, row.available, row.requested));
            }
        });
        (result.map(drop), budget.remaining(), refusal)
    };
    assert_eq!(admit(work, bytes, bytes), (Ok(()), (0, 0), None));
    assert_eq!(
        admit(work, bytes, bytes - 1),
        (Err(WitnessError::Limit), (work, bytes), Some((
            "registry_scratch", [work, bytes - 1], [0, bytes],
        ))),
    );
    assert_eq!(
        admit(init - 1, bytes, bytes),
        (Err(WitnessError::Limit), (init - 1, bytes), Some((
            "registry_init", [init - 1, bytes], [init, bytes],
        ))),
    );
    assert_eq!(
        admit(work, bytes - 1, bytes),
        (Err(WitnessError::Limit), (work, bytes - 1), Some((
            "registry_init", [work, bytes - 1], [init, bytes],
        ))),
    );
}
