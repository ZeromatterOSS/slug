//! Compact original-root lookup after validating the complete draft mapping.
use std::mem::size_of;

use allocative::Allocative;

use super::*;

#[derive(Debug, Allocative)]
pub(in crate::published_value) enum OriginalSlots {
    Empty,
    Absent,
    Span(SlotSpan),
    Spans(Box<[SlotSpan]>),
    Dense(Box<[Option<PublishedRootSlot>]>),
}

#[derive(Clone, Copy, Debug, Allocative)]
pub(in crate::published_value) struct SlotSpan {
    first_node: u32,
    end: u32,
    first_slot: PublishedRootSlot,
}

impl SlotSpan {
    fn get(&self, node: PublishedNodeId) -> Option<PublishedRootSlot> {
        let offset = node.0.checked_sub(self.first_node)?;
        (node.0 < self.end).then(|| PublishedRootSlot(self.first_slot.0 + offset))
    }

    // Carry at most one unfinished run. A gap in either index space closes it.
    fn push(current: &mut Option<Self>, row: u32, slot: Option<PublishedRootSlot>) -> Option<Self> {
        let slot = slot?;
        if let Some(span) = current.as_mut()
            && row == span.end
            && slot.0 == span.first_slot.0 + (span.end - span.first_node)
        {
            span.end += 1;
            return None;
        }
        current.replace(Self {
            first_node: row,
            end: row + 1,
            first_slot: slot,
        })
    }
}

impl OriginalSlots {
    pub(in crate::published_value) fn get(
        &self,
        node: PublishedNodeId,
    ) -> Option<PublishedRootSlot> {
        match self {
            Self::Empty | Self::Absent => None,
            Self::Span(span) => span.get(node),
            Self::Spans(spans) => {
                let split = spans.partition_point(|span| span.first_node <= node.0);
                spans.get(split.checked_sub(1)?)?.get(node)
            }
            Self::Dense(slots) => slots.get(node.index()).copied().flatten(),
        }
    }

    pub(in crate::published_value) fn record_count(&self) -> usize {
        match self {
            Self::Empty => 0,
            Self::Absent | Self::Span(_) => 1,
            Self::Spans(spans) => spans.len(),
            Self::Dense(slots) => slots.len(),
        }
    }
}

impl PublishedValueArenaBuilder {
    pub(super) fn finish_original_slots(
        &mut self,
        root_count: usize,
    ) -> Result<OriginalSlots, PublishedValueError> {
        let mut current = None;
        let mut spans = 0;
        for (index, (row, slot)) in self.rows.iter().zip(&self.slots).enumerate() {
            if slot.is_some_and(|slot| slot.index() >= root_count) {
                return Err(PublishedValueError::Invalid("original slot"));
            }
            if slot.is_none()
                && !matches!(
                    row,
                    Some(PublishedNode::Code(_) | PublishedNode::Cell { .. })
                )
            {
                return Err(PublishedValueError::Invalid("missing original slot"));
            }
            spans += usize::from(SlotSpan::push(&mut current, index as u32, *slot).is_some());
        }
        spans += usize::from(current.is_some());
        let dense_bytes = self.slots.len() * size_of::<Option<PublishedRootSlot>>();

        let packed = if spans <= 1 {
            match current {
                Some(span) => OriginalSlots::Span(span),
                None if self.slots.is_empty() => OriginalSlots::Empty,
                None => OriginalSlots::Absent,
            }
        } else {
            let span_bytes = spans * size_of::<SlotSpan>();
            if span_bytes >= dense_bytes
                || span_bytes > BYTE_LIMIT - self.bytes
                || self.slots.len() > NODE_LIMIT - self.charged_visits()
            {
                return Ok(OriginalSlots::Dense(
                    std::mem::take(&mut self.slots).into_boxed_slice(),
                ));
            }
            // A second pass is needed only for multi-span storage. Pay its
            // entire work and allocation while the original draft is live.
            for _ in 0..self.slots.len() {
                self.charge_visit()?;
            }
            self.charge_bytes(span_bytes)?;
            let mut packed = Vec::with_capacity(spans);
            let mut current = None;
            for (row, slot) in self.slots.iter().copied().enumerate() {
                packed.extend(SlotSpan::push(&mut current, row as u32, slot));
            }
            packed.extend(current);
            debug_assert_eq!(packed.len(), spans);
            OriginalSlots::Spans(packed.into_boxed_slice())
        };
        // reserve paid every draft slot. Its storage ends here for these forms.
        self.producer_scratch_bytes += dense_bytes;
        self.slots = Vec::new();
        Ok(packed)
    }
}
