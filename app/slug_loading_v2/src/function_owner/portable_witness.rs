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

const MAPPING_MEMO_ENTRIES: usize = 8;
const MAX_MEMO_MAPPING_BACKING: usize = 8 << 10;
type OrderedRepositoryMapping = [(ApparentRepoName, CanonicalRepoName)];

struct MappingWitness {
    mapping: Weak<OrderedRepositoryMapping>,
    digest: [u8; 32],
}

/// A caller shares this meter across its optional witnesses. Failed frames
/// consume work and bytes. The fixed memo has no strong mapping or closure
/// owner and bounds retained weak slice backing to 64 KiB.
pub struct BzlWitnessBudget {
    fields: usize,
    bytes: usize,
    mapping_memo: [Option<MappingWitness>; MAPPING_MEMO_ENTRIES],
    next_mapping: usize,
    memoize_mappings: bool,
}

impl BzlWitnessBudget {
    pub fn new(fields: usize, bytes: usize) -> Self {
        Self {
            fields: fields.min(slug_build_api_v2::callable_graph::CALLABLE_GRAPH_NODE_LIMIT),
            bytes: bytes.min(slug_build_api_v2::callable_graph::CALLABLE_GRAPH_BYTE_LIMIT),
            mapping_memo: std::array::from_fn(|_| None),
            next_mapping: 0,
            memoize_mappings: true,
        }
    }

    /// The caller pays each mapping traversal and retains no weak backing.
    pub fn without_mapping_memo(fields: usize, bytes: usize) -> Self {
        Self {
            memoize_mappings: false,
            ..Self::new(fields, bytes)
        }
    }

    fn mapping_witness(&mut self, mapping: &Arc<OrderedRepositoryMapping>) -> Result<[u8; 32]> {
        let memoizable = self.memoize_mappings
            && std::mem::size_of_val(mapping.as_ref())
                .saturating_add(2 * std::mem::size_of::<usize>())
                <= MAX_MEMO_MAPPING_BACKING;
        if memoizable {
            for row in self.mapping_memo.iter().flatten() {
                self.fields = self.fields.checked_sub(1).ok_or(BzlWitnessError::Limit)?;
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

    fn frame(&mut self, prefix: &[u8], bytes: &[u8]) -> Result {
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
        let mapping = self.budget.mapping_witness(&key.repository_mapping)?;
        self.bytes(&mapping)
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
    prove: impl FnOnce(&mut BzlWitnessBudget) -> Result<[u8; 32]>,
) -> std::result::Result<[u8; 32], WitnessError> {
    let (work, bytes) = budget.remaining();
    let mut bzl = BzlWitnessBudget::without_mapping_memo(work, bytes);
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
    prove: impl FnOnce(&mut BzlWitnessBudget) -> Result<[u8; 32]>,
) -> std::result::Result<(), WitnessError> {
    writer.child(|budget| metered_bzl_witness(budget, prove))
}

/// The existing portable callable source proof under the shared owner meter.
#[doc(hidden)]
pub fn configured_callable_source_witness(
    authority: &CallableSourceAuthority,
    budget: &mut WitnessBudget,
) -> std::result::Result<[u8; 32], WitnessError> {
    metered_bzl_witness(budget, |budget| portable_bzl_source_witness(authority, budget))
}

/// Feed the existing exact BzlLoad owner receipt into a configured-owner meter.
#[doc(hidden)]
pub fn write_configured_bzl_owner(
    writer: &mut WitnessWriter<'_>,
    owner: &FunctionEvaluationOwner,
) -> std::result::Result<(), WitnessError> {
    write_bzl_subdigest(writer, |budget| portable_bzl_owner_witness(owner, budget))
}

pub(crate) fn write_configured_sources(
    writer: &mut WitnessWriter<'_>,
    definition: &BzlModuleIdentity,
    rows: &crate::SourceTableRows,
) -> std::result::Result<(), WitnessError> {
    write_bzl_subdigest(writer, |budget| {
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

/// Read only the two private, producer-authenticated Loading owner parts.
pub fn portable_bzl_owner_witness(
    owner: &FunctionEvaluationOwner,
    budget: &mut BzlWitnessBudget,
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
    let mut writer = BzlWitnessWriter::new(budget, b"slug-portable-bzl-owner-v1")?;
    // Stable owner equality includes the full root environment. Validity
    // compares local row fields and the independent ordered reference plan.
    key(&mut writer, &root.key)?;
    root.key
        .environment
        .write_witness_environment(&mut writer)?;
    writer.count(validity.rows.len())?;
    for row in &*validity.rows {
        key(&mut writer, &row.key)?;
        writer.bytes(&row.source_digest)?;
        writer.bytes(&row.fingerprint)?;
        writer.text(row.source.source())?;
        writer.count(row.children.len())?;
        for child in &*row.children {
            key(&mut writer, child)?;
        }
    }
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
    assert_eq!(witness(&first).unwrap(), witness(&same).unwrap());
    assert_ne!(witness(&first).unwrap(), witness(&changed).unwrap());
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
