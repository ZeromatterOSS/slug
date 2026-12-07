//! Compact original-root lookup after validating the complete draft mapping.
use std::mem::size_of;

use allocative::Allocative;

use super::*;

#[derive(Debug, Allocative)]
pub(in crate::published_value) enum OriginalSlots {
    Empty,
    Absent,
    Identity,
    Span(SlotSpan),
    Spans(Vec<SlotSpan>),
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
        rows: usize,
    ) -> Option<PublishedRootSlot> {
        match self {
            Self::Empty | Self::Absent => None,
            Self::Identity => (node.index() < rows).then_some(PublishedRootSlot(node.0)),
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
            Self::Empty | Self::Identity => 0,
            Self::Absent | Self::Span(_) => 1,
            Self::Spans(spans) => spans.len(),
            Self::Dense(slots) => slots.len(),
        }
    }
}

impl PublishedValueArenaBuilder {
    pub(super) fn place_original_slots(
        &self,
        root_count: usize,
        mut place: impl FnMut(usize) -> Result<(), PublishedValueError>,
    ) -> Result<(), PublishedValueError> {
        for index in 0..self.slots.len() {
            self.checked_original_slot(index, root_count)?;
            place(index)?;
        }
        Ok(())
    }

    fn checked_original_slot(
        &self,
        index: usize,
        root_count: usize,
    ) -> Result<Option<PublishedRootSlot>, PublishedValueError> {
        let slot = self.slots[index];
        if slot.is_some_and(|slot| slot.index() >= root_count) {
            return Err(PublishedValueError::Invalid("original slot"));
        }
        if slot.is_none()
            && !matches!(
                self.rows[index],
                Some(PublishedNode::Code(_) | PublishedNode::Cell { .. })
            )
        {
            return Err(PublishedValueError::Invalid("missing original slot"));
        }
        Ok(slot)
    }

    pub(super) fn finish_original_slots(
        &mut self,
        root_count: usize,
        mut place: impl FnMut(usize) -> Result<(), PublishedValueError>,
    ) -> Result<OriginalSlots, PublishedValueError> {
        let dense_bytes = self.slots.len() * size_of::<Option<PublishedRootSlot>>();
        let max_spans = dense_bytes.saturating_sub(1) / size_of::<SlotSpan>();
        let mut current = None;
        let mut spans = Some(Vec::new());
        for index in 0..self.slots.len() {
            let slot = self.checked_original_slot(index, root_count)?;
            place(index)?;
            if let Some(packed) = &mut spans
                && let Some(completed) = SlotSpan::push(&mut current, index as u32, slot)
                && !self.append_slot_span(packed, completed, max_spans)?
            {
                // Keep validating the original cells after the dense choice.
                self.producer_scratch_bytes += packed.capacity() * size_of::<SlotSpan>();
                spans = None;
            }
        }

        let Some(mut spans) = spans else {
            return Ok(OriginalSlots::Dense(
                std::mem::take(&mut self.slots).into_boxed_slice(),
            ));
        };
        let packed = match current {
            None if self.slots.is_empty() => OriginalSlots::Empty,
            None => OriginalSlots::Absent,
            // Every checked row derives its original slot from its own ID.
            Some(span)
                if spans.is_empty()
                    && span.first_node == 0
                    && span.first_slot.index() == 0
                    && span.end as usize == self.slots.len() =>
            {
                OriginalSlots::Identity
            }
            Some(span) if spans.is_empty() => OriginalSlots::Span(span),
            Some(span) => {
                // The preceding append left capacity and work for this tail.
                self.charge_visit()?;
                spans.push(span);
                OriginalSlots::Spans(spans)
            }
        };
        // reserve paid every draft slot. Its storage ends here for these forms.
        self.producer_scratch_bytes += dense_bytes;
        self.slots = Vec::new();
        Ok(packed)
    }

    fn append_slot_span(
        &mut self,
        spans: &mut Vec<SlotSpan>,
        completed: SlotSpan,
        max_spans: usize,
    ) -> Result<bool, PublishedValueError> {
        let needed = spans.len() + 2; // Include the new unfinished span.
        if needed > max_spans || NODE_LIMIT - self.charged_visits() < 2 {
            return Ok(false);
        }
        let capacity = spans.capacity();
        if needed > capacity {
            let next = (2 * capacity).max(needed).min(max_spans);
            let cell = size_of::<SlotSpan>();
            if next * cell > BYTE_LIMIT - self.bytes {
                return Ok(false);
            }
            self.producer_scratch()
                .charge_parts((next - capacity) * cell, capacity * cell)?;
            spans.reserve_exact(next - spans.len());
        }
        self.charge_visit()?;
        spans.push(completed);
        Ok(true)
    }
}
