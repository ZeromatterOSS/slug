//! One original ordered raw table and its complete immutable publication guard.
use std::sync::Arc;

use allocative::Allocative;
use compact_str::CompactString;
use slug_build_api_v2::published_value::ImmutablePublicationInput;
use slug_build_api_v2::published_value::PublicationShape;
use slug_build_api_v2::published_value::SharedPublicationInput;

use crate::BzlModuleSourceProvenance;
use crate::bzl_module::semantic_evaluation::budget::Budget;

pub(crate) mod inherited;
mod mapping;
#[path = "source_table/prepare.rs"]
pub(crate) mod prepare;
pub(crate) type Rows = Arc<[(CompactString, BzlModuleSourceProvenance)]>;

/// Ordered source provenance with diagnostic filenames.
#[derive(Debug, Clone, Allocative)]
pub struct SourceTableRows(SourceRows);

#[derive(Debug, Clone, Allocative)]
enum SourceRows {
    Explicit(Rows),
    Projected(Arc<[BzlModuleSourceProvenance]>),
}

impl SourceTableRows {
    pub(crate) fn explicit(rows: Rows) -> Self {
        Self(SourceRows::Explicit(rows))
    }

    pub(crate) fn effective_rows(&self) -> Option<&Arc<[BzlModuleSourceProvenance]>> {
        match &self.0 {
            SourceRows::Explicit(_) => None,
            SourceRows::Projected(rows) => Some(rows),
        }
    }

    #[cfg(test)]
    pub(crate) fn explicit_rows(&self) -> &Rows {
        match &self.0 {
            SourceRows::Explicit(rows) => rows,
            SourceRows::Projected(_) => panic!("expected explicit source filenames"),
        }
    }

    pub fn len(&self) -> usize {
        match &self.0 {
            SourceRows::Explicit(rows) => rows.len(),
            SourceRows::Projected(rows) => rows.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn iter(&self) -> impl ExactSizeIterator<Item = (&str, &BzlModuleSourceProvenance)> + '_ {
        (0..self.len()).map(|index| match &self.0 {
            SourceRows::Explicit(rows) => (rows[index].0.as_str(), &rows[index].1),
            SourceRows::Projected(rows) => {
                let source = &rows[index];
                (
                    projected_filename(source).expect("validated source filename"),
                    source,
                )
            }
        })
    }

    pub(crate) fn provenance(&self) -> impl Iterator<Item = &BzlModuleSourceProvenance> + '_ {
        (0..self.len()).map(|index| match &self.0 {
            SourceRows::Explicit(rows) => &rows[index].1,
            SourceRows::Projected(rows) => &rows[index],
        })
    }
}

impl PartialEq for SourceTableRows {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (SourceRows::Projected(a), SourceRows::Projected(b)) => {
                Arc::ptr_eq(a, b)
                    || (a.len() == b.len()
                        && a.iter().zip(b.iter()).all(|(left, right)| {
                            left == right
                                && left
                                    .identity
                                    .source
                                    .workspace_path()
                                    .map(std::path::Path::as_os_str)
                                    == right
                                        .identity
                                        .source
                                        .workspace_path()
                                        .map(std::path::Path::as_os_str)
                        }))
            }
            (SourceRows::Explicit(a), SourceRows::Explicit(b)) => a == b,
            _ => self.iter().eq(other.iter()),
        }
    }
}
impl Eq for SourceTableRows {}

fn projected_filename(source: &BzlModuleSourceProvenance) -> Option<&str> {
    let origin = &source.identity.source;
    match origin.workspace_path() {
        Some(path) => path.to_str(),
        None => origin
            .repository_filename()
            .or_else(|| {
                origin
                    .builtin_repository_coordinate()
                    .map(|(_, _, filename)| filename)
            })
            .or_else(|| origin.catalog_relative_path()),
    }
}

#[derive(Debug, Allocative)]
struct SourceIdentityTable {
    raw: SourceTableRows,
    publication: crate::bzl_environment::publication::PublicationMetadata,
}
impl ImmutablePublicationInput for SourceIdentityTable {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn retained_shape(&self) -> PublicationShape {
        self.publication.full()
    }
    fn intrinsic_shape(&self) -> PublicationShape {
        self.publication.intrinsic()
    }
    fn shared_inputs(&self) -> &[SharedPublicationInput] {
        self.publication.children()
    }
}

/// Private fields bind the exact raw allocation to ONE successful descriptor.
#[derive(Debug, Clone, Allocative)]
pub(crate) struct CertifiedSourceTable {
    table: Arc<SourceIdentityTable>,
    declarations: [SharedPublicationInput; 1],
}
impl CertifiedSourceTable {
    pub(crate) fn raw(&self) -> &SourceTableRows {
        &self.table.raw
    }
    pub(crate) fn shares_descriptor(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.table, &other.table)
    }
    #[cfg(test)]
    pub(crate) fn descriptor_strong_count(&self) -> usize {
        Arc::strong_count(&self.table)
    }
    pub(crate) fn mapping_inputs(&self) -> &[SharedPublicationInput] {
        self.table.publication.children()
    }
    /// Match the allocation guarded by an already declared mapping body.
    pub(crate) fn covers_mapping(
        &self,
        mapping: &mapping::Raw,
        mut visit: impl FnMut() -> Result<(), String>,
    ) -> Result<bool, String> {
        for input in self.mapping_inputs() {
            visit()?;
            let body = input
                .downcast_ref::<mapping::Body>()
                .ok_or_else(|| "invalid source table mapping proof".to_owned())?;
            if body.guards(mapping) {
                return Ok(true);
            }
        }
        Ok(false)
    }
    pub(crate) fn declarations(&self) -> &[SharedPublicationInput] {
        &self.declarations
    }
    pub(crate) fn capture(&self, work: &mut Budget) -> Result<Self, String> {
        self.charge_capture(work)?;
        Ok(self.clone())
    }

    pub(crate) fn charge_capture(&self, work: &mut Budget) -> Result<(), String> {
        work.charge(4, std::mem::size_of::<Self>())
    }
}
impl PartialEq for CertifiedSourceTable {
    fn eq(&self, other: &Self) -> bool {
        self.raw() == other.raw()
    }
}
impl Eq for CertifiedSourceTable {}
impl std::ops::Deref for CertifiedSourceTable {
    type Target = SourceTableRows;
    fn deref(&self) -> &Self::Target {
        self.raw()
    }
}

/// Read-only provenance remains available after a refused original preparation.
#[derive(Debug)]
pub(crate) enum SourceTableCapture {
    Complete(CertifiedSourceTable),
    Refused { raw: SourceTableRows, error: String },
}
impl SourceTableCapture {
    pub(crate) fn from_raw(raw: Rows, work: &mut Budget) -> Self {
        let result = (|| {
            work.charge(1, std::mem::size_of::<Rows>())?;
            let mut plan = prepare::Plan::new(raw.len(), work)?;
            for (name, source) in &*raw {
                plan.prefix(source, work)?;
                for (a, c) in &*source.identity.repository_mapping {
                    plan.mapping(a, c, work)?;
                }
                plan.filename(name, work)?;
            }
            work.charge(1, plan.shape().bytes)?;
            plan.prepay_finish(work)?;
            plan.finish(&raw)
        })();
        match result {
            Ok(table) => Self::Complete(table),
            Err(error) => Self::Refused {
                raw: SourceTableRows::explicit(raw),
                error,
            },
        }
    }
    pub(crate) fn raw(&self) -> &SourceTableRows {
        match self {
            Self::Complete(table) => table.raw(),
            Self::Refused { raw, .. } => raw,
        }
    }
    pub(crate) fn certified(&self, work: &mut Budget) -> Result<CertifiedSourceTable, String> {
        // Pay BEFORE reading the stored result, even on a refused preparation.
        work.charge(1, std::mem::size_of::<&Self>())?;
        match self {
            Self::Complete(table) => table.capture(work),
            Self::Refused { error, .. } => {
                work.charge(1, error.len())?;
                Err(error.clone())
            }
        }
    }
}

#[cfg(test)]
#[path = "source_table/tests.rs"]
mod tests;
