//! Closed declarations for the exact environments held by these native rows.
use starlark_map::Hashed;
use starlark_map::small_map::BoundedMapError;
use starlark_map::small_map::SmallMap;

use super::*;
use crate::bzl_environment::BzlEnvironmentInputs;
use crate::bzl_environment::publication_shape;
use crate::bzl_environment::references::EnvironmentReferencePlan;
use crate::bzl_module::semantic_evaluation::budget::Budget;

impl ImmutablePublicationInput for BzlEnvironmentInputs {
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn retained_shape(&self) -> PublicationShape {
        self.publication().full()
    }
    fn intrinsic_shape(&self) -> PublicationShape {
        self.publication().intrinsic()
    }
    fn shared_inputs(&self) -> &[SharedPublicationInput] {
        self.publication().children()
    }
}

pub(super) fn uses(
    rows: &[Arc<LocalBzlInput>],
) -> impl Iterator<Item = &Arc<BzlEnvironmentInputs>> + Clone {
    rows.iter().flat_map(|row| {
        std::iter::once(&row.key.environment).chain(row.children.iter().map(|key| &key.environment))
    })
}
fn operations(work: &mut PublicationShape, count: usize, bytes: usize) -> anyhow::Result<()> {
    add_shape(
        work,
        PublicationShape {
            visits: count,
            bytes,
            ..zero_shape()
        },
        0,
    )
}
pub(super) fn table_shape(
    references: &EnvironmentReferencePlan,
    work: &mut PublicationShape,
) -> anyhow::Result<(PublicationShape, usize)> {
    // The cached length and fixed table arithmetic are new work, not free facts.
    operations(
        work,
        1,
        std::mem::size_of::<Budget>() + std::mem::size_of::<usize>(),
    )?;
    let (table, count) = references
        .owner_table_budget()
        .map_err(anyhow::Error::msg)?;
    Ok((publication_shape(table), count))
}
fn peak(retained: PublicationShape, work: PublicationShape) -> anyhow::Result<()> {
    crate::bzl_module::semantic_evaluation::budget::admit_peak(
        PeakContext::new(
            PeakOwner::FunctionOwner,
            PeakPhase::NativeTransfer,
            FirstLedger::NativeRetained,
        ),
        Budget {
            records: retained.visits,
            bytes: retained.bytes,
            depth: retained.depth,
        },
        Budget {
            records: work.visits,
            bytes: work.bytes,
            depth: work.depth,
        },
        0,
    )
    .map_err(anyhow::Error::msg)
}
fn overflow() -> anyhow::Error {
    anyhow::anyhow!("environment shared reference overflow")
}

fn memo_error(error: BoundedMapError<anyhow::Error>) -> anyhow::Error {
    match error {
        BoundedMapError::Operation(error) => error,
        BoundedMapError::AllocationFailed => {
            anyhow::anyhow!("environment catalog memo allocation failed")
        }
        _ => overflow(),
    }
}

/// No guard is cloned here. Rows retain every borrowed env/catalog until this
/// scratch set drops; actual addresses are only a no-ABA physical admission key.
pub(super) fn admit_catalogs(
    rows: &[Arc<LocalBzlInput>],
    count: usize,
    retained: &mut PublicationShape,
    work: &mut PublicationShape,
) -> anyhow::Result<()> {
    // The existing declarations own the guards, including catalogs outside
    // a source proof. Pay for the walk and charge memo growth on first use.
    operations(work, count.checked_mul(3).ok_or_else(overflow)?, 0)?;
    operations(
        work,
        1,
        std::mem::size_of::<Budget>()
            + 8 * std::mem::size_of::<usize>()
            + std::mem::size_of::<SmallMap<usize, ()>>(),
    )?;
    peak(*retained, *work)?;
    let mut admitted = SmallMap::<usize, ()>::new();
    let mut environments = uses(rows);
    for _ in 0..count {
        let environment = environments
            .next()
            .ok_or_else(|| anyhow::anyhow!("environment declaration count mismatch"))?;
        if let Some(catalog) = environment.own_catalog() {
            // Both actual pointer read and lookup precede any cached body read.
            operations(work, 2, 0)?;
            let key = Hashed::new(catalog.pointer().1);
            if admitted
                .get_hashed_bounded(
                    key.hash(),
                    |pointer| Ok(pointer == key.key()),
                    |visits, bytes| operations(work, visits, bytes),
                )
                .map_err(memo_error)?
                .is_none()
            {
                operations(work, 2, std::mem::size_of::<Budget>())?;
                add_shape(retained, publication_shape(catalog.physical_budget()), 1)?;
                peak(*retained, *work)?;
                admitted
                    .try_insert_unique_hashed_bounded(key, (), |visits, bytes| {
                        operations(work, visits, bytes)?;
                        peak(*retained, *work)
                    })
                    .map_err(memo_error)?;
            }
        }
    }
    anyhow::ensure!(
        environments.next().is_none(),
        "environment declaration count mismatch"
    );
    peak(*retained, *work)
}

/// Reconstruct the former direct handle array for independent storage oracles.
/// Production retains these complete bodies through its declared row DAG.
#[cfg(test)]
pub(super) fn append(rows: &[Arc<LocalBzlInput>], out: &mut Vec<SharedPublicationInput>) {
    for environment in uses(rows) {
        out.push(SharedPublicationInput::new(environment.clone()));
        if let Some(catalog) = environment.own_catalog() {
            out.push(catalog.shared());
        }
    }
}

#[cfg(test)]
#[path = "environment_publication/tests.rs"]
mod tests;
