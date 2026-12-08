//! Carry canonical counts from successful inspection of immutable draft rows.
use std::mem::size_of;

use super::*;

#[derive(Default, Debug)]
pub(in crate::published_value::builder) struct RowFacts {
    retained: usize,
    native: usize,
    bytes: usize,
}

impl RowFacts {
    fn new(records: usize, native: Option<usize>, size_headers: usize) -> Self {
        Self {
            retained: records.saturating_add(native.unwrap_or(0)),
            native: native.unwrap_or(0),
            bytes: size_headers * size_of::<usize>()
                + usize::from(native.is_some()) * size_of::<NativeCertificate>(),
        }
    }

    fn add(&mut self, row: Self) {
        self.retained = self.retained.saturating_add(row.retained);
        self.native = self.native.saturating_add(row.native);
        self.bytes = self.bytes.saturating_add(row.bytes);
    }

    pub(in crate::published_value::builder) fn configured_target(
        identity: &crate::AnalysisTargetIdentity,
        providers: usize,
    ) -> Self {
        // The row owns one identity and each provider has a descriptor and view edge.
        Self::new(
            1 + metadata::target_identity_facts(identity) + providers * 2,
            None,
            0,
        )
    }

    pub(in crate::published_value::builder) fn add_native_provider(&mut self, visits: usize) {
        self.add(Self::new(0, Some(visits), 0));
    }
}

pub(in crate::published_value::builder) enum InspectedRow<'a> {
    Counted(RowFacts),
    Deferred(Option<&'a PublishedCode>),
}

impl<'a> InspectedRow<'a> {
    /// These rows need only fixed fields, checked array lengths or an existing
    /// strict native certificate. The ordinary row inspection has checked each
    /// edge. The row and edge references still contribute their full counts.
    pub(in crate::published_value::builder) fn inspect(row: &'a PublishedNode) -> Self {
        let facts = match row {
            PublishedNode::Function(function) => return Self::Deferred(Some(&function.code)),
            PublishedNode::Code(code) => return Self::Deferred(Some(code)),
            PublishedNode::Intrinsic(_)
            | PublishedNode::ConfiguredTarget { .. }
            | PublishedNode::CcVariables(_) => return Self::Deferred(None),
            PublishedNode::FileTarget(target) => {
                let visits = match &target.default {
                    FileTargetDefault::View(_) => None,
                    FileTargetDefault::Source(files) => Some(files.retained_visits()),
                };
                RowFacts::new(
                    2 + target
                        .identity
                        .as_ref()
                        .map_or(0, metadata::target_identity_facts),
                    visits,
                    0,
                )
            }
            PublishedNode::Native(atom) => RowFacts::new(1, Some(atom.retained_visits()), 0),
            PublishedNode::SourceArtifact(file) => RowFacts {
                retained: 1 + file.body_facts(),
                native: file.body_facts(),
                bytes: 0,
            },
            PublishedNode::Provider(provider) => RowFacts::new(
                1 + provider.identity.body_facts() + provider.name_body_facts(),
                provider
                    .files_to_run
                    .as_ref()
                    .map(|files| files.retained_visits()),
                1,
            ),
            PublishedNode::Struct { names, .. } => RowFacts::new(1 + names.len(), None, 1),
            PublishedNode::ProviderConstructor(constructor) => RowFacts::new(
                2 + metadata::constructor_names(&constructor.schema).len()
                    + usize::from(constructor.init.is_some()),
                None,
                1,
            ),
            PublishedNode::Depset(depset) => {
                RowFacts::new(1 + depset.successors.record_count(), None, 1)
            }
            PublishedNode::RawProviderConstructor { .. } => RowFacts::new(2, None, 0),
            PublishedNode::Cell { contents } => {
                RowFacts::new(1 + usize::from(contents.is_some()), None, 0)
            }
            PublishedNode::Set(_)
            | PublishedNode::List(_)
            | PublishedNode::Tuple(_)
            | PublishedNode::Dictionary(_)
            | PublishedNode::Leaf(_) => RowFacts::new(1, None, 0),
        };
        Self::Counted(facts)
    }

    pub(in crate::published_value::builder) fn code(&self) -> Option<&'a PublishedCode> {
        match self {
            Self::Deferred(code) => *code,
            Self::Counted(_) => None,
        }
    }

    pub(in crate::published_value::builder) fn into_facts(self) -> Option<RowFacts> {
        match self {
            Self::Counted(facts) => Some(facts),
            Self::Deferred(_) => None,
        }
    }
}

#[derive(Default, Debug)]
pub(in crate::published_value::builder) struct DraftRows {
    installed: usize,
    counted: RowFacts,
    deferred_count: usize,
    // The inline word covers small drafts. The bitmap preserves row-ID order
    // even when callers install previously reserved rows out of order.
    deferred_first: u64,
    deferred_tail: Vec<u64>,
}

impl PublishedValueArenaBuilder {
    pub(in crate::published_value::builder) fn record_row_facts(
        &mut self,
        id: PublishedNodeId,
        facts: Option<RowFacts>,
    ) -> Result<(), PublishedValueError> {
        if let Some(facts) = facts {
            self.row_facts.counted.add(facts);
        } else {
            self.charge_visit()?;
            let word = id.index() / 64;
            let bits = if let Some(index) = word.checked_sub(1) {
                let len = self.row_facts.deferred_tail.len();
                if index >= len {
                    for _ in len..=index {
                        self.charge_visit()?;
                    }
                    let capacity = self.row_facts.deferred_tail.capacity();
                    if index >= capacity {
                        let next = (index + 1).max(2 * capacity);
                        self.producer_scratch()
                            .charge_bytes(next * size_of::<u64>())?;
                        self.row_facts.deferred_tail.reserve_exact(next - len);
                    }
                    self.row_facts.deferred_tail.resize(index + 1, 0);
                }
                &mut self.row_facts.deferred_tail[index]
            } else {
                &mut self.row_facts.deferred_first
            };
            *bits |= 1 << (id.index() % 64);
            self.row_facts.deferred_count += 1;
        }
        self.row_facts.installed += 1;
        Ok(())
    }
}

impl DraftRows {
    pub(super) fn deferred_count(&self) -> usize {
        self.deferred_count
    }

    pub(super) fn count_installed(
        &self,
        rows: usize,
        meter: &mut Meter<'_>,
    ) -> Result<(), PublishedValueError> {
        meter.work()?;
        if self.installed != rows {
            return Err(PublishedValueError::Invalid("incomplete row"));
        }
        meter.bytes(self.counted.bytes)?;
        meter.add(self.counted.retained)?;
        meter.native += self.counted.native;
        Ok(())
    }

    pub(super) fn certify<B: checked_backing::Backing>(
        &self,
        draft: &Draft<'_>,
        sources: &mut sources::LocalSources,
        meter: &mut Meter<'_>,
    ) -> Result<(), PublishedValueError> {
        self.count_installed(draft.rows.len(), meter)?;
        if self.deferred_count == 0 {
            return Ok(());
        }
        let words = std::iter::once(self.deferred_first).chain(self.deferred_tail.iter().copied());
        for (word, mut bits) in words.enumerate() {
            meter.work()?;
            while bits != 0 {
                let id = 64 * word + bits.trailing_zeros() as usize;
                bits &= bits - 1;
                certify_row::<B>(&draft.rows[id], draft, sources, meter)?;
            }
        }
        Ok(())
    }
}
