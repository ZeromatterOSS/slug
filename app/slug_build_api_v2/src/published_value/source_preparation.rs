//! Same-builder payment for one actual, constructor-validated source allocation.
use std::mem::align_of;
use std::mem::size_of;
use std::num::NonZeroU32;

use super::*;
use crate::callable_graph::CallableSourceAuthorityInputs;
use crate::callable_graph::MappingVolumes;
use crate::callable_graph::PreparedCallableSourceAuthority;

#[derive(Debug)]
struct PaidAuthority {
    guard: CallableSourceAuthority,
    bytes: usize,
}
#[derive(Debug, Default)]
pub(super) struct SourcePreparations {
    paid: fxhash::FxHashMap<usize, PaidAuthority>,
    volumes: MappingVolumes,
    credit: usize,
    header_admitted: bool,
}

#[derive(Debug, Default, Allocative)]
pub(super) struct SourceUse {
    pub(super) paid_locally: bool,
    // Store one plus the row count so an unaudited authority needs no tag.
    mapping_rows: Option<NonZeroU32>,
    all_mappings_paid: bool,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct MappingUse {
    pub(super) rows: u32,
    pub(super) all_paid: bool,
}

impl SourceUse {
    pub(super) fn local() -> Self {
        Self {
            paid_locally: true,
            ..Self::default()
        }
    }

    pub(super) fn mappings(&self) -> Option<MappingUse> {
        self.mapping_rows.map(|rows| MappingUse {
            rows: rows.get() - 1,
            all_paid: self.all_mappings_paid,
        })
    }

    /// The enclosing seal paid the source body. Its mapping tally and any
    /// proved mapping payments can be cited from a borrower.
    pub(super) fn borrowed(&self) -> Self {
        Self {
            paid_locally: false,
            mapping_rows: self.mapping_rows,
            all_mappings_paid: self.all_mappings_paid,
        }
    }

    pub(super) fn remember_mappings(&mut self, rows: usize, paid: bool) {
        // The complete authority constructor caps all mapping facts at 65,536.
        self.mapping_rows = NonZeroU32::new(rows as u32 + 1);
        self.all_mappings_paid = paid;
    }
}

/// Source admissions owned by a draft while its checked rows are relocated.
pub(super) struct RelocatedSources {
    paid_locally: fxhash::FxHashMap<usize, SourceUse>,
    // Prevent an address in the payment table from naming another allocation.
    _guards: Vec<CallableSourceAuthority>,
}

impl PublishedValueArenaBuilder {
    /// Audit borrowed source tables, then admit the complete retained output
    /// before cloning the root or any owning guards.
    pub fn publish_source_authority(
        &mut self,
        source: CallableSourceAuthorityInputs<'_>,
    ) -> Result<CallableSourceAuthority, PublishedValueError> {
        self.charge_visit()?;
        let bound = source.identity_count();
        // The ordinal index is allocated during audit and becomes part of
        // the retained output. All other audit allocations are scratch.
        let index_bytes = CallableSourceAuthority::mapping_backing_index_bytes(bound);
        let scratch =
            size_of::<PreparedCallableSourceAuthority<CallableSourceAuthorityInputs<'_>>>();
        let audit_scratch = self
            .source_preparations
            .volumes
            .growth_scratch_bytes(bound)
            .inspect_err(|_| self.failed_budget = true)?;
        self.begin_source_preparation(index_bytes, 0, scratch, bound, audit_scratch)?
            .finish_borrowed(source)
    }

    pub(super) fn take_relocated_sources(&mut self) -> RelocatedSources {
        RelocatedSources {
            paid_locally: std::mem::take(&mut self.source_seen),
            _guards: std::mem::take(&mut self.sources),
        }
    }

    pub(super) fn admit_row_source(
        &mut self,
        source: &CallableSourceAuthority,
        relocated: Option<&RelocatedSources>,
    ) -> Result<(), PublishedValueError> {
        let identity = source.storage_identity();
        if self.source_seen.contains_key(&identity) {
            return Ok(());
        }
        if let Some(prior) = self.inherited_source_use(identity)? {
            self.charge_bytes(SOURCE_REFERENCE_BYTES)?;
            self.record_source_use(source, identity, prior);
            return Ok(());
        }
        let needs_replay = if let Some(admissions) = relocated {
            self.charge_visit()?;
            let paid_locally = admissions
                .paid_locally
                .get(&identity)
                .ok_or(PublishedValueError::Invalid(
                    "relocated callable source payment",
                ))?
                .paid_locally;
            if paid_locally {
                self.retain_relocated_bytes(source.byte_cost())?;
            } else {
                // The original draft may have shared the mapping bytes
                // through an import that this region does not keep.
                self.charge_bytes(source.byte_cost())?;
            }
            false
        } else if self.prepared_source_audit(source)?.is_some() {
            false
        } else {
            self.charge_bytes(source.byte_cost())?;
            true
        };
        self.charge_bytes(SOURCE_REFERENCE_BYTES)?;
        if needs_replay {
            for _ in 0..source.fact_count() {
                self.charge_visit()?;
            }
        }
        self.record_source_use(source, identity, SourceUse::local());
        Ok(())
    }

    pub(super) fn record_source_use(
        &mut self,
        source: &CallableSourceAuthority,
        identity: usize,
        usage: SourceUse,
    ) {
        self.source_seen.insert(identity, usage);
        self.record_closure_key(ClosureKey::Source(identity));
        self.sources.push(source.clone());
    }
}

/// A trusted native producer's borrowed complete source-output admission.
///
/// R plus transfer scratch stays fully paid; complete final Q must fit R.
/// Successful finish also pays complete native constructor work. This proves payment in this builder and
/// binds it to the exact successfully validated authority allocation, not the
/// completeness of an arbitrary Rust caller's pre-copy forecast. Abandonment
/// poisons the builder, including after an ignored error. No credit transfers.
#[must_use]
pub struct PublicationSourcePreparation<'a> {
    builder: &'a mut PublishedValueArenaBuilder,
    retained_output: usize,
    identity_bound: usize,
    next_credit: usize,
    finished: bool,
}
impl PublishedValueArenaBuilder {
    /// Admit complete final output and the reviewed consumed Vec backings.
    /// `retained_output` must cover full constructor Q; `output_transfer` may
    /// classify only temporary backing, never moved elements or source payload.
    /// `identity_bound` prepays the complete native audit memo before output
    /// clones and is checked against actual Data before its allocation.
    pub fn begin_source_authority(
        &mut self,
        retained_output: usize,
        output_transfer: usize,
        mapping_scratch: usize,
        identity_bound: usize,
    ) -> Result<PublicationSourcePreparation<'_>, PublishedValueError> {
        let audit_scratch =
            CallableSourceAuthority::publication_audit_scratch_bytes(identity_bound)
                .inspect_err(|_| self.failed_budget = true)?;
        self.begin_source_preparation(
            retained_output,
            output_transfer,
            mapping_scratch,
            identity_bound,
            audit_scratch,
        )
    }

    fn begin_source_preparation(
        &mut self,
        retained_output: usize,
        output_transfer: usize,
        mapping_scratch: usize,
        identity_bound: usize,
        audit_scratch: usize,
    ) -> Result<PublicationSourcePreparation<'_>, PublishedValueError> {
        let result = (|| {
            let count = self
                .source_preparations
                .paid
                .len()
                .checked_add(1)
                .filter(|n| *n <= NODE_LIMIT)
                .ok_or(PublishedValueError::Limit("source preparation entries"))?;
            let next_credit = map_peak(count)?;
            let growth = next_credit
                .checked_sub(self.source_preparations.credit)
                .ok_or(PublishedValueError::Invalid("source preparation credit"))?;
            let header = if self.source_preparations.header_admitted {
                0
            } else {
                size_of::<SourcePreparations>()
            };
            let scratch = output_transfer
                .checked_add(mapping_scratch)
                .and_then(|n| n.checked_add(audit_scratch))
                .and_then(|n| n.checked_add(header))
                .and_then(|n| n.checked_add(size_of::<PublicationSourcePreparation<'_>>()))
                .and_then(|n| n.checked_add(size_of::<PreparedCallableSourceAuthority>()))
                .and_then(|n| n.checked_add(growth))
                .and_then(|n| n.checked_add(size_of::<PaidAuthority>()))
                .ok_or(PublishedValueError::Limit("source preparation bytes"))?;
            // Preserve output+mapping admission before pending native/host work.
            // Only transferred Vec backing and dropped proof/token storage
            // are temporary; full final Q must remain in retained_output.
            self.producer_scratch()
                .charge_parts(retained_output, scratch)?;
            self.source_preparations.header_admitted = true;
            // Prepay the actual finish probe and insertion before any output or
            // mapping guard copies. No admission remains at the commit point.
            self.charge_visit()?;
            self.charge_visit()?;
            Ok(next_credit)
        })();
        match result {
            Ok(next_credit) => Ok(PublicationSourcePreparation {
                builder: self,
                retained_output,
                identity_bound,
                next_credit,
                finished: false,
            }),
            Err(error) => {
                self.failed_budget = true;
                Err(error)
            }
        }
    }
    // A committed entry proves BOTH Q payment and completed native work,
    // tied to this exact authority allocation in this builder.
    pub(super) fn prepared_source_audit(
        &mut self,
        source: &CallableSourceAuthority,
    ) -> Result<Option<usize>, PublishedValueError> {
        // Both the lookup and conditional guard check are paid before borrowing
        // the entry. A miss conservatively retains this fixed encounter charge.
        self.charge_visit()?;
        self.charge_visit()?;
        match self
            .source_preparations
            .paid
            .get(&source.storage_identity())
        {
            Some(entry) if entry.guard.shares_storage_with(source) => Ok(Some(entry.bytes)),
            Some(_) => {
                self.failed_budget = true;
                Err(PublishedValueError::Invalid("source payment guard"))
            }
            None => Ok(None),
        }
    }
}
impl PublicationSourcePreparation<'_> {
    pub fn charge_visit(&mut self) -> Result<(), PublishedValueError> {
        self.builder.charge_visit()
    }
    pub fn finish(
        mut self,
        data: crate::CallableSourceAuthorityData,
    ) -> Result<CallableSourceAuthority, PublishedValueError> {
        let result = self.finish_inner(data);
        self.finished = result.is_ok();
        result
    }
    fn finish_inner(
        &mut self,
        data: crate::CallableSourceAuthorityData,
    ) -> Result<CallableSourceAuthority, PublishedValueError> {
        if self.builder.failed_budget {
            return Err(PublishedValueError::Limit("poisoned source preparation"));
        }
        // The complete maximum memo peak was paid before returning this token.
        // Actual native work is charged before each operation; this entry cannot
        // be minted from byte payment alone or from a foreign constructor.
        let data =
            CallableSourceAuthority::prepare_for_publication(data, self.identity_bound, || {
                self.builder.charge_visit()
            })?;
        let bytes = data.byte_cost();
        if bytes > self.retained_output {
            return Err(PublishedValueError::Invalid(
                "source authority underpayment",
            ));
        }
        self.commit(data)
    }

    fn finish_borrowed(
        mut self,
        source: CallableSourceAuthorityInputs<'_>,
    ) -> Result<CallableSourceAuthority, PublishedValueError> {
        let result = (|| {
            // The builder keeps completed authorities alive across the audit.
            // The pending input guards any new keys until commit or poison.
            let mut volumes = std::mem::take(&mut self.builder.source_preparations.volumes);
            let audited = CallableSourceAuthority::prepare_borrowed_for_publication(
                source,
                self.identity_bound,
                &mut volumes,
                || self.builder.charge_visit(),
            );
            self.builder.source_preparations.volumes = volumes;
            let data = audited?;
            let remaining = data.byte_cost().checked_sub(self.retained_output).ok_or(
                PublishedValueError::Invalid("source authority index payment"),
            )?;
            self.builder.charge_bytes(remaining)?;
            self.commit(data.materialize())
        })();
        self.finished = result.is_ok();
        result
    }

    fn commit(
        &mut self,
        data: PreparedCallableSourceAuthority,
    ) -> Result<CallableSourceAuthority, PublishedValueError> {
        let bytes = data.byte_cost();
        let authority = data.finish();
        let key = authority.storage_identity();
        if self.builder.source_preparations.paid.contains_key(&key) {
            return Err(PublishedValueError::Invalid(
                "source preparation allocation",
            ));
        }
        self.builder.source_preparations.paid.insert(
            key,
            PaidAuthority {
                guard: authority.clone(),
                bytes,
            },
        );
        self.builder.source_preparations.credit = self.next_credit;
        Ok(authority)
    }
    pub fn abort(self) {
        // Drop poisons without refunding any accepted construction forecast.
    }
}
impl Drop for PublicationSourcePreparation<'_> {
    fn drop(&mut self) {
        if !self.finished {
            self.builder.failed_budget = true;
        }
    }
}
fn map_peak(count: usize) -> Result<usize, PublishedValueError> {
    // Existing guarded proof-map policy: min4, bucket/control/alignment and
    // old/new rehash coexistence, using actual private entry sizes.
    count
        .max(4)
        .checked_mul(8)
        .and_then(|n| {
            size_of::<(usize, PaidAuthority)>()
                .checked_add(16)
                .and_then(|cell| cell.checked_add(align_of::<(usize, PaidAuthority)>()))
                .and_then(|cell| n.checked_mul(cell))
        })
        .and_then(|n| n.checked_add(size_of::<fxhash::FxHashMap<usize, PaidAuthority>>()))
        .ok_or(PublishedValueError::Limit("source preparation bytes"))
}

#[cfg(test)]
#[path = "source_preparation/tests.rs"]
mod tests;
