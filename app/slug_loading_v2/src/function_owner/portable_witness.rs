//! Portable BzlLoad identity commits the exact retained equality fields.

use std::sync::Weak;

use sha2::Digest;
use sha2::Sha256;
use slug_build_api_v2::CallableSourceAuthority;
use slug_build_api_v2::analysis_value::owner_witness::{WitnessBudget, WitnessError, WitnessWriter};
use slug_identity_v2::ApparentRepoName;
use slug_identity_v2::CanonicalRepoName;

use super::*;
use crate::bzl_module::BzlModuleContext;
use crate::bzl_module::semantic_evaluation::facts::LocalFacts;

#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub enum BzlWitnessError {
    Limit,
    UnsupportedOrigin,
    InvalidOwner,
}

#[cfg(feature = "native-probe-observer")]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BzlOwnerBudgetRefusal {
    pub component: &'static str,
    pub available: [usize; 2],
    pub requested: [usize; 2],
}

#[cfg(feature = "native-probe-observer")]
struct BzlOwnerBudgetProbe {
    component: &'static str,
    refusal: Option<BzlOwnerBudgetRefusal>,
}

const MAPPING_MEMO_ENTRIES: usize = 8;
const MAX_MEMO_MAPPING_BACKING: usize = 8 << 10;
type OrderedRepositoryMapping = [(ApparentRepoName, CanonicalRepoName)];

struct MappingWitness {
    mapping: Weak<OrderedRepositoryMapping>,
    digest: [u8; 32],
}

const SCOPED_MAPPING_MEMO_BYTES: usize =
    std::mem::size_of::<[Option<MappingWitness>; MAPPING_MEMO_ENTRIES]>()
        + std::mem::size_of::<usize>();

#[derive(Clone, Copy, Eq, PartialEq)]
enum MappingMemo {
    Disabled,
    Bounded,
    Scoped,
    ScopedPaid,
}

/// A caller shares this meter across its optional witnesses. Failed frames
/// consume work and bytes. The fixed memo has no strong mapping or closure
/// owner and bounds retained weak slice backing to 64 KiB.
pub struct BzlWitnessBudget {
    fields: usize,
    bytes: usize,
    mapping_memo: [Option<MappingWitness>; MAPPING_MEMO_ENTRIES],
    next_mapping: usize,
    mapping_memo_mode: MappingMemo,
    #[cfg(feature = "native-probe-observer")]
    probe: Option<BzlOwnerBudgetProbe>,
}

impl BzlWitnessBudget {
    pub fn new(fields: usize, bytes: usize) -> Self {
        Self {
            fields: fields.min(slug_build_api_v2::callable_graph::CALLABLE_GRAPH_NODE_LIMIT),
            bytes: bytes.min(slug_build_api_v2::callable_graph::CALLABLE_GRAPH_BYTE_LIMIT),
            mapping_memo: std::array::from_fn(|_| None),
            next_mapping: 0,
            mapping_memo_mode: MappingMemo::Bounded,
            #[cfg(feature = "native-probe-observer")]
            probe: None,
        }
    }

    /// The caller pays each mapping traversal and retains no weak backing.
    pub fn without_mapping_memo(fields: usize, bytes: usize) -> Self {
        Self {
            mapping_memo_mode: MappingMemo::Disabled,
            ..Self::new(fields, bytes)
        }
    }

    /// Temporarily cap a callable proof to the containing receipt's work.
    #[doc(hidden)]
    pub fn within_work<T>(&mut self, allowed: usize, proof: impl FnOnce(&mut Self) -> T) -> (T, usize) {
        let kept = self.fields.saturating_sub(allowed);
        self.fields -= kept;
        let offered = self.fields;
        let result = proof(self);
        let spent = offered - self.fields;
        self.fields += kept;
        (result, spent)
    }

    /// Canonical preimage allowance shared by legacy and configured bodies.
    #[doc(hidden)]
    pub fn preimage_bytes(&self) -> usize {
        self.bytes
    }

    #[doc(hidden)]
    pub fn charge_preimage_bytes(&mut self, bytes: usize) -> std::result::Result<(), WitnessError> {
        self.bytes = self.bytes.checked_sub(bytes).ok_or(WitnessError::Limit)?;
        Ok(())
    }

    fn admit_mapping_memo(&mut self, mapping: &OrderedRepositoryMapping) -> bool {
        if self.mapping_memo_mode == MappingMemo::Disabled
            || std::mem::size_of_val(mapping)
                .saturating_add(2 * std::mem::size_of::<usize>())
                > MAX_MEMO_MAPPING_BACKING
        {
            return false;
        }
        if matches!(
            self.mapping_memo_mode,
            MappingMemo::Scoped | MappingMemo::ScopedPaid
        ) && mapping.len() < MAPPING_MEMO_ENTRIES / 2
        {
            // The raw subdigest visits a domain, count, and two names per
            // row. Skip short mappings whose full scan costs no more than
            // the worst successful memo lookup plus one insertion.
            return false;
        }
        if self.mapping_memo_mode == MappingMemo::Scoped {
            // All mapping slices in this mode are borrowed from one live
            // immutable owner. That owner keeps their strong guards through
            // the call, so only the inline memo needs a scratch debit.
            let Some(bytes) = self.bytes.checked_sub(SCOPED_MAPPING_MEMO_BYTES) else {
                self.mapping_memo_mode = MappingMemo::Disabled;
                return false;
            };
            self.bytes = bytes;
            self.mapping_memo_mode = MappingMemo::ScopedPaid;
        }
        true
    }

    fn mapping_witness(&mut self, mapping: &Arc<OrderedRepositoryMapping>) -> Result<[u8; 32]> {
        let memoizable = self.admit_mapping_memo(mapping);
        if memoizable {
            // Entries fill one contiguous prefix before the replacement ring
            // wraps. Charge each occupied probe through the first exact hit.
            for row in self.mapping_memo.iter().map_while(Option::as_ref) {
                if self.fields == 0 {
                    #[cfg(feature = "native-probe-observer")]
                    if let Some(probe) = self.probe.as_mut() {
                        probe.refusal.get_or_insert(BzlOwnerBudgetRefusal {
                            component: probe.component,
                            available: [0, self.bytes],
                            requested: [1, 0],
                        });
                    }
                    return Err(BzlWitnessError::Limit);
                }
                self.fields -= 1;
                // Weak custody prevents allocation reuse, including after
                // the last strong owner drops. This is a memo lookup only.
                if std::ptr::eq(row.mapping.as_ptr(), Arc::as_ptr(mapping)) {
                    return Ok(row.digest);
                }
            }
        }
        let mut writer = BzlWitnessWriter::new(self, b"slug-portable-bzl-repository-mapping-v1")?;
        writer.count(mapping.len())?;
        for (apparent, canonical) in &**mapping {
            writer.text(apparent.as_str())?;
            writer.text(canonical.as_str())?;
        }
        let digest = writer.finish();
        if memoizable {
            if self.mapping_memo_mode == MappingMemo::ScopedPaid {
                // Keep one visit for the caller's digest frame. A completed
                // digest is usable even when there is no work to cache it.
                if self.fields < 2 {
                    return Ok(digest);
                }
                self.fields -= 1;
            }
            self.mapping_memo[self.next_mapping] = Some(MappingWitness {
                mapping: Arc::downgrade(mapping),
                digest,
            });
            self.next_mapping = (self.next_mapping + 1) % MAPPING_MEMO_ENTRIES;
        }
        Ok(digest)
    }
}

type Result<T = ()> = std::result::Result<T, BzlWitnessError>;

pub(crate) struct BzlWitnessWriter<'a> {
    hash: Sha256,
    budget: &'a mut BzlWitnessBudget,
}

impl<'a> BzlWitnessWriter<'a> {
    fn new(budget: &'a mut BzlWitnessBudget, domain: &[u8]) -> Result<Self> {
        let mut writer = Self {
            hash: Sha256::new(),
            budget,
        };
        writer.bytes(domain)?;
        Ok(writer)
    }

    #[cfg(feature = "native-probe-observer")]
    pub(crate) fn probe_at(&mut self, component: &'static str) -> Option<&'static str> {
        self.budget
            .probe
            .as_mut()
            .map(|probe| std::mem::replace(&mut probe.component, component))
    }

    #[cfg(feature = "native-probe-observer")]
    pub(crate) fn probe_is_at(&self, component: &str) -> bool {
        self.budget
            .probe
            .as_ref()
            .is_some_and(|probe| probe.component == component)
    }

    fn frame(&mut self, prefix: &[u8], bytes: &[u8]) -> Result {
        #[cfg(feature = "native-probe-observer")]
        if let Some(probe) = self.budget.probe.as_mut() {
            let size = prefix.len().saturating_add(bytes.len());
            if self.budget.fields == 0 || self.budget.bytes < size {
                probe.refusal.get_or_insert(BzlOwnerBudgetRefusal {
                    component: probe.component,
                    available: [self.budget.fields, self.budget.bytes],
                    requested: [1, size],
                });
            }
        }
        self.budget.fields = self
            .budget
            .fields
            .checked_sub(1)
            .ok_or(BzlWitnessError::Limit)?;
        self.budget.bytes = self
            .budget
            .bytes
            .checked_sub(
                prefix
                    .len()
                    .checked_add(bytes.len())
                    .ok_or(BzlWitnessError::Limit)?,
            )
            .ok_or(BzlWitnessError::Limit)?;
        self.hash.update(prefix);
        self.hash.update(bytes);
        Ok(())
    }

    pub(crate) fn tag(&mut self, tag: u8) -> Result {
        self.frame(&[tag], &[])
    }

    pub(crate) fn count(&mut self, count: usize) -> Result {
        let count = u64::try_from(count).map_err(|_| BzlWitnessError::Limit)?;
        self.frame(&count.to_be_bytes(), &[])
    }

    pub(crate) fn bytes(&mut self, bytes: &[u8]) -> Result {
        let length = u64::try_from(bytes.len()).map_err(|_| BzlWitnessError::Limit)?;
        self.frame(&length.to_be_bytes(), bytes)
    }

    pub(crate) fn text(&mut self, text: &str) -> Result {
        self.bytes(text.as_bytes())
    }

    pub(crate) fn identity(&mut self, key: &BzlModuleIdentity) -> Result {
        if let Some((repo, path)) = key.source.archive_coordinate() {
            self.tag(2)?;
            self.text(repo.as_str())?;
            self.bytes(path.as_os_str().as_encoded_bytes())?;
        } else if let Some((repo, path)) = key.source.generated_file_coordinate() {
            self.tag(4)?;
            self.text(repo.as_str())?;
            self.bytes(path.as_os_str().as_encoded_bytes())?;
        } else if let Some((catalog, path, filename)) = key.source.builtin_repository_coordinate() {
            self.tag(3)?;
            self.text(catalog)?;
            self.text(path)?;
            self.text(filename)?;
        } else if let Some((catalog, path)) = key
            .source
            .builtin_catalog()
            .zip(key.source.catalog_relative_path())
        {
            self.tag(1)?;
            self.text(catalog)?;
            self.text(path)?;
        } else {
            return Err(BzlWitnessError::UnsupportedOrigin);
        }
        let package = key.label.package();
        self.text(package.repo().as_str())?;
        self.text(package.package().as_str())?;
        self.text(key.label.target().as_str())?;
        match key.label.mapping_id() {
            Some(mapping) => {
                self.tag(1)?;
                self.text(mapping.as_str())?;
            }
            None => self.tag(0)?,
        }
        if key.repository_mapping.is_empty() {
            return self.tag(0);
        }
        self.tag(1)?;
        #[cfg(feature = "native-probe-observer")]
        let component = self.probe_at("mapping");
        let mapping = self.budget.mapping_witness(&key.repository_mapping);
        #[cfg(feature = "native-probe-observer")]
        if let Some(component) = component {
            self.probe_at(component);
        }
        self.bytes(&mapping?)
    }

    pub(crate) fn semantic_rows(&mut self, rows: &[Arc<LocalFacts>]) -> Result {
        let key =
            |writer: &mut Self, key: &crate::bzl_module::semantic_evaluation::facts::StableKey| {
                writer.identity(&key.identity)?;
                writer.text(&key.source_name)?;
                writer.tag(match key.context {
                    BzlModuleContext::Build => 0,
                    BzlModuleContext::Bzlmod => 1,
                })
            };
        self.count(rows.len())?;
        for row in rows {
            key(self, &row.key)?;
            self.bytes(&row.source)?;
            self.count(row.bindings.len())?;
            for binding in &*row.bindings {
                self.text(&binding.raw)?;
                key(self, &binding.child)?;
            }
        }
        Ok(())
    }

    fn finish(self) -> [u8; 32] {
        self.hash.finalize().into()
    }
}

fn metered_bzl_witness(
    budget: &mut WitnessBudget,
    mapping_memo: MappingMemo,
    prove: impl FnOnce(&mut BzlWitnessBudget) -> Result<[u8; 32]>,
) -> std::result::Result<[u8; 32], WitnessError> {
    let (work, bytes) = budget.remaining();
    let mut bzl = BzlWitnessBudget::new(work, bytes);
    bzl.mapping_memo_mode = mapping_memo;
    let before = (bzl.fields, bzl.bytes);
    let result = prove(&mut bzl);
    budget.charge(before.0 - bzl.fields, before.1 - bzl.bytes)?;
    result.map_err(|error| match error {
        BzlWitnessError::Limit => WitnessError::Limit,
        BzlWitnessError::UnsupportedOrigin => WitnessError::Unsupported,
        BzlWitnessError::InvalidOwner => WitnessError::Invalid,
    })
}

fn write_bzl_subdigest(
    writer: &mut WitnessWriter<'_>,
    mapping_memo: MappingMemo,
    prove: impl FnOnce(&mut BzlWitnessBudget) -> Result<[u8; 32]>,
) -> std::result::Result<(), WitnessError> {
    writer.child(|budget| metered_bzl_witness(budget, mapping_memo, prove))
}

/// The existing portable callable source proof under the shared owner meter.
#[doc(hidden)]
pub fn configured_callable_source_witness(
    authority: &CallableSourceAuthority,
    budget: &mut WitnessBudget,
) -> std::result::Result<[u8; 32], WitnessError> {
    metered_bzl_witness(budget, MappingMemo::Disabled, |budget| {
        portable_bzl_source_witness(authority, budget)
    })
}

/// Feed the existing exact BzlLoad owner receipt into a configured-owner meter.
#[doc(hidden)]
pub fn write_configured_bzl_owner(
    writer: &mut WitnessWriter<'_>,
    owner: &FunctionEvaluationOwner,
) -> std::result::Result<(), WitnessError> {
    // The memo dies before this borrowed owner and every mapping it supplied.
    write_bzl_subdigest(writer, MappingMemo::Scoped, |budget| {
        portable_bzl_owner_witness(owner, budget)
    })
}

/// Commit the same portable owner with producer-bound source hashes.
#[doc(hidden)]
pub fn write_compact_configured_bzl_owner(
    writer: &mut WitnessWriter<'_>,
    owner: &FunctionEvaluationOwner,
) -> std::result::Result<(), WitnessError> {
    // The bound-source encoding still uses the same exact mapping digest
    // for the root identity, ordered rows, children and reference plan.
    write_bzl_subdigest(writer, MappingMemo::Scoped, |budget| {
        portable_bzl_owner_witness_with_source(owner, budget, OwnerSourceFrame::BoundDigest)
    })
}

#[cfg(feature = "native-probe-observer")]
#[doc(hidden)]
pub fn observe_compact_configured_bzl_owner(
    writer: &mut WitnessWriter<'_>,
    owner: &FunctionEvaluationOwner,
) -> (
    std::result::Result<(), WitnessError>,
    Option<BzlOwnerBudgetRefusal>,
) {
    observe_configured_bzl_owner(writer, owner, OwnerSourceFrame::BoundDigest)
}

#[cfg(feature = "native-probe-observer")]
#[doc(hidden)]
pub fn observe_canonical_configured_bzl_owner(
    writer: &mut WitnessWriter<'_>,
    owner: &FunctionEvaluationOwner,
) -> (
    std::result::Result<(), WitnessError>,
    Option<BzlOwnerBudgetRefusal>,
) {
    observe_configured_bzl_owner(writer, owner, OwnerSourceFrame::Text)
}

#[cfg(feature = "native-probe-observer")]
fn observe_configured_bzl_owner(
    writer: &mut WitnessWriter<'_>,
    owner: &FunctionEvaluationOwner,
    source_frame: OwnerSourceFrame,
) -> (
    std::result::Result<(), WitnessError>,
    Option<BzlOwnerBudgetRefusal>,
) {
    let mut refusal = None;
    let mut proved = false;
    let result = write_bzl_subdigest(writer, MappingMemo::Scoped, |budget| {
        budget.probe = Some(BzlOwnerBudgetProbe {
            component: "owner_header",
            refusal: None,
        });
        let result = portable_bzl_owner_witness_with_source(owner, budget, source_frame);
        refusal = budget.probe.take().and_then(|probe| probe.refusal);
        proved = result.is_ok();
        result
    });
    if proved && result == Err(WitnessError::Limit) {
        // WitnessWriter::child appends one 32-byte digest in a 9-byte bytes frame.
        // The rejected outer charge is atomic, so its remaining balance is exact.
        let (work, bytes) = writer.budget().remaining();
        refusal = Some(BzlOwnerBudgetRefusal {
            component: "owner_digest",
            available: [work, bytes],
            requested: [1, 41],
        });
    }
    (result, refusal)
}

pub(crate) fn write_configured_sources(
    writer: &mut WitnessWriter<'_>,
    definition: &BzlModuleIdentity,
    rows: &crate::SourceTableRows,
) -> std::result::Result<(), WitnessError> {
    write_bzl_subdigest(writer, MappingMemo::Disabled, |budget| {
        let mut source = BzlWitnessWriter::new(budget, b"slug-configured-implementation-sources-v1")?;
        source.identity(definition)?;
        source.count(rows.len())?;
        // Projected and explicit source tables compare by the same effective
        // rows for portable origins. identity rejects ambient Workspace rows.
        for (name, row) in rows.iter() {
            source.text(name)?;
            source.identity(&row.identity)?;
            source.bytes(&row.source_digest)?;
        }
        Ok(source.finish())
    })
}

enum OwnerSourceFrame {
    Text,
    BoundDigest,
}

/// Read only the two private, producer-authenticated Loading owner parts.
pub fn portable_bzl_owner_witness(
    owner: &FunctionEvaluationOwner,
    budget: &mut BzlWitnessBudget,
) -> Result<[u8; 32]> {
    portable_bzl_owner_witness_with_source(owner, budget, OwnerSourceFrame::Text)
}

fn portable_bzl_owner_witness_with_source(
    owner: &FunctionEvaluationOwner,
    budget: &mut BzlWitnessBudget,
    source_frame: OwnerSourceFrame,
) -> Result<[u8; 32]> {
    if owner.domain() != FunctionOwnerDomain::BzlLoad {
        return Err(BzlWitnessError::InvalidOwner);
    }
    let stable = owner
        .stable_key()
        .as_any()
        .downcast_ref::<BzlStableOwner>()
        .ok_or(BzlWitnessError::InvalidOwner)?;
    let validity = owner
        .input_validity()
        .as_any()
        .downcast_ref::<BzlInputValidity>()
        .ok_or(BzlWitnessError::InvalidOwner)?;
    let root = stable.root();
    if !validity
        .rows
        .first()
        .is_some_and(|row| Arc::ptr_eq(row, root))
    {
        return Err(BzlWitnessError::InvalidOwner);
    }
    let key = |writer: &mut BzlWitnessWriter<'_>, key: &BzlStableKey| {
        writer.identity(&key.identity)?;
        writer.tag(u8::from(key.bazel_internal_strings))
    };
    let domain: &[u8] = match source_frame {
        OwnerSourceFrame::Text => b"slug-portable-bzl-owner-v1",
        OwnerSourceFrame::BoundDigest => b"slug-portable-bzl-owner-bound-source-v2",
    };
    let mut writer = BzlWitnessWriter::new(budget, domain)?;
    // Stable owner equality includes the full root environment. Validity
    // compares local row fields and the independent ordered reference plan.
    #[cfg(feature = "native-probe-observer")]
    writer.probe_at("root_key");
    key(&mut writer, &root.key)?;
    #[cfg(feature = "native-probe-observer")]
    writer.probe_at("root_environment");
    root.key
        .environment
        .write_witness_environment(&mut writer)?;
    #[cfg(feature = "native-probe-observer")]
    writer.probe_at("row_header");
    writer.count(validity.rows.len())?;
    for row in &*validity.rows {
        #[cfg(feature = "native-probe-observer")]
        writer.probe_at("row_fields");
        key(&mut writer, &row.key)?;
        writer.bytes(&row.source_digest)?;
        writer.bytes(&row.fingerprint)?;
        #[cfg(feature = "native-probe-observer")]
        writer.probe_at("row_source");
        match source_frame {
            OwnerSourceFrame::Text => writer.text(row.source.source())?,
            OwnerSourceFrame::BoundDigest => {
                if !row.source_digest_bound {
                    return Err(BzlWitnessError::UnsupportedOrigin);
                }
                // The SHA frame above covers the exact CodeMap text in this row.
                writer.count(row.source.source().len())?;
            }
        }
        #[cfg(feature = "native-probe-observer")]
        writer.probe_at("row_edges");
        writer.count(row.children.len())?;
        for child in &*row.children {
            key(&mut writer, child)?;
        }
    }
    #[cfg(feature = "native-probe-observer")]
    writer.probe_at("reference_plan");
    validity.references.write_witness(&mut writer)?;
    Ok(writer.finish())
}

/// Code's independently retained source authority also participates in
/// publication equality alongside its defining function owner.
pub fn portable_bzl_source_witness(
    authority: &CallableSourceAuthority,
    budget: &mut BzlWitnessBudget,
) -> Result<[u8; 32]> {
    let mut writer = BzlWitnessWriter::new(budget, b"slug-portable-callable-source-v1")?;
    let data = authority.data();
    writer.identity(&data.root)?;
    writer.count(data.direct_children.len())?;
    for child in &*data.direct_children {
        writer.identity(child)?;
    }
    writer.count(data.environment_bindings.len())?;
    for binding in &*data.environment_bindings {
        writer.text(&binding.global)?;
        writer.text(&binding.export)?;
        writer.identity(&binding.module)?;
    }
    writer.count(data.reachable.len())?;
    for module in &*data.reachable {
        writer.identity(&module.identity)?;
        writer.bytes(&module.source_digest)?;
    }
    writer.bytes(&data.fingerprint)?;
    Ok(writer.finish())
}

#[cfg(all(test, feature = "native-probe-observer"))]
#[test]
fn portable_owner_budget_probe_reports_the_exact_predebit_refusal() {
    for (work, bytes, remaining, retired) in [(4, 16, [3, 7], (2, 7)), (1, 64, [0, 55], (0, 55))] {
        let mut budget = BzlWitnessBudget::without_mapping_memo(work, bytes);
        budget.probe = Some(BzlOwnerBudgetProbe {
            component: "owner_header",
            refusal: None,
        });
        let mut writer = BzlWitnessWriter::new(&mut budget, b"x").unwrap();
        writer.probe_at("row_source");
        assert_eq!(writer.bytes(&[0; 9]), Err(BzlWitnessError::Limit));
        drop(writer);
        assert_eq!((budget.fields, budget.bytes), retired);
        assert_eq!(
            budget.probe.unwrap().refusal,
            Some(BzlOwnerBudgetRefusal {
                component: "row_source",
                available: remaining,
                requested: [1, 17],
            }),
        );
    }
}

#[test]
fn portable_bzl_witness_matches_private_equality_fields_and_refuses_workspace() {
    use slug_build_api_v2::ModuleSourceOrigin;

    use super::tests::manifest;
    use super::tests::owner;

    let mut manifest = manifest();
    let unportable = owner(&manifest, "def f(): return 1", false, []).unwrap();
    let witness = |value: &FunctionEvaluationOwner| {
        portable_bzl_owner_witness(value, &mut BzlWitnessBudget::new(2048, 16 << 10))
    };
    assert_eq!(
        witness(&unportable),
        Err(BzlWitnessError::UnsupportedOrigin)
    );
    manifest.root.source = ModuleSourceOrigin::builtin("proof", "api.bzl").unwrap();
    manifest.reachable = Arc::from([crate::BzlModuleSourceProvenance::new(
        manifest.root.clone(),
        [0; 32],
    )]);
    let first = owner(&manifest, "def f(): return 1", false, []).unwrap();
    let same = owner(&manifest, "def f(): return 1", false, []).unwrap();
    let changed = owner(&manifest, "def f(): return 2", false, []).unwrap();
    #[cfg(feature = "native-probe-observer")]
    {
        let expected = |writer: &mut WitnessWriter<'_>| {
            write_configured_bzl_owner(writer, &first).unwrap();
        };
        let mut plain_budget = WitnessBudget::new(2048, 16 << 10);
        let mut plain = WitnessWriter::new(&mut plain_budget, b"test").unwrap();
        expected(&mut plain);
        let plain = plain.finish();
        let mut observed_budget = WitnessBudget::new(2048, 16 << 10);
        let mut observed = WitnessWriter::new(&mut observed_budget, b"test").unwrap();
        assert_eq!(
            observe_canonical_configured_bzl_owner(&mut observed, &first),
            (Ok(()), None)
        );
        assert_eq!(observed.finish(), plain);
        assert_eq!(observed_budget.remaining(), plain_budget.remaining());

        let mut short_budget = WitnessBudget::new(2, 16 << 10);
        let mut short = WitnessWriter::new(&mut short_budget, b"test").unwrap();
        let (result, refused) = observe_canonical_configured_bzl_owner(&mut short, &first);
        assert_eq!(result, Err(WitnessError::Limit));
        let refused = refused.unwrap();
        assert_eq!(refused.component, "root_key");
        assert_eq!(refused.available[0], 0);
        assert_eq!(refused.requested, [1, 1]);
    }
    assert_eq!(witness(&first).unwrap(), witness(&same).unwrap());
    assert_ne!(witness(&first).unwrap(), witness(&changed).unwrap());
    {
        let compact_with_budget = |value: &FunctionEvaluationOwner, budget: &mut BzlWitnessBudget| {
            portable_bzl_owner_witness_with_source(value, budget, OwnerSourceFrame::BoundDigest)
        };
        let compact = |value| compact_with_budget(value, &mut BzlWitnessBudget::new(2048, 16 << 10));
        for unbound in [&first, &changed] {
            assert_eq!(compact(unbound), Err(BzlWitnessError::UnsupportedOrigin));
        }

        let mut manifest = manifest.clone();
        manifest.root.repository_mapping = (0..16)
            .map(|index| {
                let name = format!("dep_{index:02}");
                (
                    ApparentRepoName::new(&name).unwrap(),
                    CanonicalRepoName::new(&format!("{name}+")).unwrap(),
                )
            })
            .collect::<Vec<_>>()
            .into();
        manifest.reachable = Arc::from([crate::BzlModuleSourceProvenance::new(
            manifest.root.clone(),
            [0; 32],
        )]);
        let bound = |text: &str, correct_digest| {
            let code_map = CodeMap::new("same.bzl".into(), text.into());
            let source_id = code_map.id();
            let (source, digest) = BzlEvaluationSource::bind(code_map);
            let mut manifest = manifest.clone();
            if correct_digest {
                manifest.reachable = Arc::from([crate::BzlModuleSourceProvenance::new(
                    manifest.root.clone(),
                    digest,
                )]);
            }
            let environment = crate::bzl_environment::PreparedBzlEnvironment::uninjected(
                crate::bzl_environment::BzlEnvironmentMode::BzlmodBootstrap,
            )
            .unwrap();
            let context = crate::BzlModuleSourceContext::new(
                &manifest, &environment, std::iter::empty(),
            )
            .unwrap();
            bzl_evaluation_owner(
                crate::starlark_label::PreparedDefiningModuleMetadata::RawManifest {
                    manifest: &manifest,
                    transient_context: &context,
                },
                source,
                &environment,
                false,
                [],
            )
            .map(|owner| {
                let validity = owner
                    .input_validity()
                    .as_any()
                    .downcast_ref::<BzlInputValidity>()
                    .unwrap();
                assert_eq!(validity.rows[0].source.id(), source_id);
                owner
            })
        };
        let a = bound("def f(): return 1", true).unwrap();
        let b = bound("def f(): return 2", true).unwrap();
        let restored = bound("def f(): return 1", true).unwrap();
        assert_eq!(compact(&a).unwrap(), compact(&restored).unwrap());
        assert_ne!(compact(&a).unwrap(), compact(&b).unwrap());
        assert_ne!(compact(&a).unwrap(), witness(&a).unwrap());
        let mut budget = BzlWitnessBudget::new(2048, 16 << 10);
        let commitment = compact_with_budget(&a, &mut budget).unwrap();
        let (visits, bytes) = (2048 - budget.fields, (16 << 10) - budget.bytes);
        assert_eq!(
            compact_with_budget(&a, &mut BzlWitnessBudget::new(visits, bytes)),
            Ok(commitment),
        );
        for (visits, bytes) in [(visits - 1, bytes), (visits, bytes - 1)] {
            assert_eq!(
                compact_with_budget(&a, &mut BzlWitnessBudget::new(visits, bytes)),
                Err(BzlWitnessError::Limit),
            );
        }
        let mapping = &manifest.root.repository_mapping;
        let weak = Arc::weak_count(mapping);
        let proof = |(visits, bytes), memoized| {
            let mut budget = WitnessBudget::new(visits, bytes);
            let mut writer = WitnessWriter::new(&mut budget, b"configured").unwrap();
            let result = if memoized {
                write_compact_configured_bzl_owner(&mut writer, &a)
            } else {
                write_bzl_subdigest(&mut writer, MappingMemo::Disabled, |budget| {
                    compact_with_budget(&a, budget)
                })
            };
            let digest = writer.finish();
            let (work_left, bytes_left) = budget.remaining();
            (result.map(|()| digest), (visits - work_left, bytes - bytes_left))
        };
        let quoted = (2048, 16 << 10);
        let (raw, raw_debit) = proof(quoted, false);
        let (memoized, paid) = proof(quoted, true);
        assert!(raw.is_ok());
        assert_eq!(memoized, raw);
        assert!(paid.0 < raw_debit.0);
        assert_eq!(Arc::weak_count(mapping), weak);
        assert_eq!(proof(paid, true), (raw, paid));
        assert_eq!(proof((paid.0 - 1, paid.1), true).0, Err(WitnessError::Limit));
        assert_eq!(proof((paid.0, paid.1 - 1), true).0, Err(WitnessError::Limit));
        assert_eq!(proof(paid, false).0, Err(WitnessError::Limit));

        #[cfg(feature = "native-probe-observer")]
        {
            let mut budget = WitnessBudget::new(paid.0, paid.1);
            let mut writer = WitnessWriter::new(&mut budget, b"configured").unwrap();
            assert_eq!(observe_compact_configured_bzl_owner(&mut writer, &a), (Ok(()), None));
            assert_eq!(writer.finish(), raw.unwrap());
            assert_eq!(budget.remaining(), (0, 0));
        }

        let error = bound("def f(): return 2", false).unwrap_err();
        assert!(error.to_string().contains("differs from its bound CodeMap"));
    }
    let mut exact = BzlWitnessBudget::new(2048, 16 << 10);
    portable_bzl_owner_witness(&first, &mut exact).unwrap();
    let used = (2048 - exact.fields, (16 << 10) - exact.bytes);
    assert!(portable_bzl_owner_witness(&first, &mut BzlWitnessBudget::new(used.0, used.1)).is_ok());
    assert_eq!(
        portable_bzl_owner_witness(&first, &mut BzlWitnessBudget::new(used.0, used.1 - 1)),
        Err(BzlWitnessError::Limit),
    );
}

#[test]
fn generated_file_witness_and_source_table_keep_a_distinct_stable_origin() {
    use slug_build_api_v2::CallableSourceAuthorityData;
    use slug_build_api_v2::ModuleSourceOrigin;
    use slug_identity_v2::CanonicalLabel;

    use crate::bzl_environment::BzlEnvironmentMode;
    use crate::bzl_environment::PreparedBzlEnvironment;

    let repository = CanonicalRepoName::new("generated+").unwrap();
    let relative = Arc::new(std::path::PathBuf::from("symbols.bzl"));
    let mut manifest = super::tests::manifest();
    manifest.root.label = CanonicalLabel::parse("@@generated+//:symbols.bzl").unwrap();
    let generated =
        ModuleSourceOrigin::generated_repository_file(repository.clone(), relative.clone())
            .unwrap();
    let archive = ModuleSourceOrigin::registry_archive(repository, relative).unwrap();
    let name = "@@generated+//symbols.bzl";
    let workspace = ModuleSourceOrigin::Workspace(name.into());

    let witness = |manifest: &mut crate::BzlLoadManifest, origin| {
        manifest.root.source = origin;
        manifest.reachable = Arc::from([crate::BzlModuleSourceProvenance::new(
            manifest.root.clone(),
            [42; 32],
        )]);
        let authority = CallableSourceAuthority::new(CallableSourceAuthorityData {
            root: manifest.root.clone(),
            direct_children: manifest.direct_children.clone(),
            environment_bindings: Arc::from([]),
            reachable: manifest.reachable.clone(),
            fingerprint: manifest.fingerprint,
        })
        .unwrap();
        portable_bzl_source_witness(&authority, &mut BzlWitnessBudget::new(2048, 16 << 10))
    };
    let generated_digest = witness(&mut manifest, generated).unwrap();
    let env = PreparedBzlEnvironment::uninjected(BzlEnvironmentMode::BzlmodBootstrap).unwrap();
    let context = crate::BzlModuleSourceContext::new(&manifest, &env, std::iter::empty()).unwrap();
    assert_eq!(context.sources().iter().next().unwrap().0, name);
    assert_ne!(witness(&mut manifest, archive).unwrap(), generated_digest);
    assert_eq!(
        witness(&mut manifest, workspace),
        Err(BzlWitnessError::UnsupportedOrigin)
    );
}

#[test]
fn canonical_configured_bzl_owner_reuses_exact_mapping_without_reencoding() {
    use slug_build_api_v2::ModuleSourceOrigin;

    let mut manifest = super::tests::manifest();
    manifest.root.source = ModuleSourceOrigin::builtin("proof", "api.bzl").unwrap();
    manifest.root.repository_mapping = (0..16)
        .map(|index| {
            let apparent = format!("dep_{index:02}");
            let canonical = format!("{apparent}+");
            (
                ApparentRepoName::new(&apparent).unwrap(),
                CanonicalRepoName::new(&canonical).unwrap(),
            )
        })
        .collect::<Vec<_>>()
        .into();
    manifest.reachable = Arc::from([crate::BzlModuleSourceProvenance::new(
        manifest.root.clone(),
        [0; 32],
    )]);
    let owner = super::tests::owner(&manifest, "def f(): return 1", false, []).unwrap();
    let mapping = &manifest.root.repository_mapping;
    let raw_mapping_cost = {
        let mut budget = BzlWitnessBudget::without_mapping_memo(2048, 16 << 10);
        budget.mapping_witness(mapping).unwrap();
        (2048 - budget.fields, (16 << 10) - budget.bytes)
    };
    let strong = Arc::strong_count(mapping);
    let weak = Arc::weak_count(mapping);
    let proof = |(work, bytes), scoped| {
        let mut budget = WitnessBudget::new(work, bytes);
        let mut writer = WitnessWriter::new(&mut budget, b"configured").unwrap();
        let result = if scoped {
            write_configured_bzl_owner(&mut writer, &owner)
        } else {
            write_bzl_subdigest(&mut writer, MappingMemo::Disabled, |budget| {
                portable_bzl_owner_witness(&owner, budget)
            })
        };
        let digest = writer.finish();
        let (left_work, left_bytes) = budget.remaining();
        (result.map(|()| digest), (work - left_work, bytes - left_bytes))
    };
    let quoted = (2048, 16 << 10);
    let (plain, raw) = proof(quoted, false);
    let (memoized, paid) = proof(quoted, true);
    assert!(plain.is_ok());
    assert_eq!(memoized, plain);
    assert_eq!(paid.0, raw.0 - raw_mapping_cost.0 + 2);
    assert_eq!(
        paid.1,
        raw.1 - raw_mapping_cost.1 + SCOPED_MAPPING_MEMO_BYTES
    );
    assert_eq!(Arc::strong_count(mapping), strong);
    assert_eq!(Arc::weak_count(mapping), weak);
    assert_eq!(proof(paid, true), (plain, paid));
    assert_eq!(
        proof((paid.0 - 1, paid.1), true).0,
        Err(WitnessError::Limit)
    );
    assert_eq!(
        proof((paid.0, paid.1 - 1), true).0,
        Err(WitnessError::Limit)
    );
    assert_eq!(proof(paid, false).0, Err(WitnessError::Limit));

    let short: Arc<OrderedRepositoryMapping> = Arc::from(&mapping[..4]);
    let mut tight = BzlWitnessBudget::new(2048, SCOPED_MAPPING_MEMO_BYTES - 1);
    tight.mapping_memo_mode = MappingMemo::Scoped;
    let mut raw = BzlWitnessBudget::without_mapping_memo(2048, SCOPED_MAPPING_MEMO_BYTES - 1);
    let digest = raw.mapping_witness(&short).unwrap();
    assert_eq!(tight.mapping_witness(&short), Ok(digest));
    assert_eq!((tight.fields, tight.bytes), (raw.fields, raw.bytes));
    assert_eq!(Arc::weak_count(&short), 0);
}

#[test]
fn mapping_witness_reuses_authenticated_backing_and_commits_to_order() {
    let row = |apparent, canonical| {
        (
            ApparentRepoName::new(apparent).unwrap(),
            CanonicalRepoName::new(canonical).unwrap(),
        )
    };
    let a = row("one", "one+");
    let b = row("two", "two+");
    let mapping: Arc<OrderedRepositoryMapping> = Arc::from([a.clone(), b.clone()]);
    let equal_foreign: Arc<OrderedRepositoryMapping> = Arc::from([a.clone(), b.clone()]);
    let reversed: Arc<OrderedRepositoryMapping> = Arc::from([b, a]);
    assert!(!Arc::ptr_eq(&mapping, &equal_foreign));

    let mut budget = BzlWitnessBudget::new(128, 1024);
    let digest = budget.mapping_witness(&mapping).unwrap();
    let fields = budget.fields;
    let bytes = budget.bytes;
    assert_eq!(budget.mapping_witness(&mapping), Ok(digest));
    assert_eq!(budget.fields, fields - 1);
    assert_eq!(budget.bytes, bytes);
    assert_eq!(budget.mapping_witness(&equal_foreign), Ok(digest));
    assert!(budget.fields < fields - 2);
    assert!(budget.bytes < bytes);
    assert_ne!(budget.mapping_witness(&reversed).unwrap(), digest);
    assert_eq!(Arc::strong_count(&mapping), 1);

    budget.fields = 0;
    assert_eq!(
        budget.mapping_witness(&mapping),
        Err(BzlWitnessError::Limit)
    );
}
