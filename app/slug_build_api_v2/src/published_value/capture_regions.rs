//! Record region demands during original-value capture.
use std::mem::size_of;

use super::regions::LinkedRow;
use super::*;

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct RowDemand {
    pub(super) consumers: u64,
    pub(super) sent: u64,
}

#[derive(Debug, Default)]
pub(super) struct CapturedRegions {
    links: Vec<LinkedRow>,
    masks: Vec<RowDemand>,
    active: u64,
}

impl CapturedRegions {
    pub(super) fn set_group(&mut self, group: Option<usize>) -> Result<(), PublishedValueError> {
        self.active = match group {
            None => 0,
            Some(group) if group < u64::BITS as usize => 1 << group,
            Some(_) => return Err(PublishedValueError::Limit("retention root groups")),
        };
        Ok(())
    }

    pub(super) fn reserve_next(
        &mut self,
        node: PublishedNodeId,
        tied_to: Option<PublishedNodeId>,
        charge: impl FnOnce(usize, usize) -> Result<(), PublishedValueError>,
    ) -> Result<(), PublishedValueError> {
        assert_eq!(self.links.len(), node.index());
        let needed = node.index() + 1;
        let capacity = |old: usize| (2 * old).max(needed).min(NODE_LIMIT);
        let (old_links, old_masks) = (self.links.capacity(), self.masks.capacity());
        let next_links = if needed > old_links {
            capacity(old_links)
        } else {
            old_links
        };
        let next_masks = if needed > old_masks {
            capacity(old_masks)
        } else {
            old_masks
        };
        if next_links != old_links || next_masks != old_masks {
            charge(
                (next_links - old_links) * size_of::<LinkedRow>()
                    + (next_masks - old_masks) * size_of::<RowDemand>(),
                (if next_links != old_links {
                    old_links
                } else {
                    0
                }) * size_of::<LinkedRow>()
                    + (if next_masks != old_masks {
                        old_masks
                    } else {
                        0
                    }) * size_of::<RowDemand>(),
            )?;
            if next_links != old_links {
                self.links.reserve_exact(next_links - self.links.len());
            }
            if next_masks != old_masks {
                self.masks.reserve_exact(next_masks - self.masks.len());
            }
        }
        let link = if let Some(existing) = tied_to {
            // Join the known component as the record is written. Creating a
            // singleton first would require another visit to rewrite its leader.
            let leader = self.links[existing.index()].leader;
            let head = &mut self.links[leader as usize];
            let link = LinkedRow {
                leader,
                next: head.next,
                members: 1,
            };
            head.next = node.0;
            head.members += 1;
            self.masks[leader as usize].consumers |= self.active;
            link
        } else {
            LinkedRow::single(node.0)
        };
        self.links.push(link);
        self.masks.push(RowDemand {
            consumers: self.active,
            sent: 0,
        });
        Ok(())
    }

    pub(super) fn retain(&mut self, node: PublishedNodeId) -> Result<(), PublishedValueError> {
        let root = self
            .links
            .get(node.index())
            .ok_or(PublishedValueError::Invalid("retention node"))?
            .leader;
        self.masks[root as usize].consumers |= self.active;
        Ok(())
    }

    pub(super) fn tie(
        &mut self,
        left: PublishedNodeId,
        right: PublishedNodeId,
        charge: impl FnOnce(usize) -> Result<(), PublishedValueError>,
    ) -> Result<(), PublishedValueError> {
        let mut keep = self.links[left.index()].leader as usize;
        let mut move_rows = self.links[right.index()].leader as usize;
        if keep == move_rows {
            return Ok(());
        }
        if self.links[keep].members < self.links[move_rows].members {
            std::mem::swap(&mut keep, &mut move_rows);
        }
        // Updating only the smaller ring makes later leader reads constant
        // time. A row changes leader at most log2(node limit) times.
        charge(self.links[move_rows].members as usize)?;
        let mut row = move_rows;
        loop {
            self.links[row].leader = keep as u32;
            row = self.links[row].next as usize;
            if row == move_rows {
                break;
            }
        }
        self.links[keep].members += self.links[move_rows].members;
        let next = self.links[keep].next;
        self.links[keep].next = self.links[move_rows].next;
        self.links[move_rows].next = next;
        self.masks[keep].consumers |= self.masks[move_rows].consumers;
        Ok(())
    }

    pub(super) fn into_parts(self) -> (Vec<LinkedRow>, Vec<RowDemand>) {
        (self.links, self.masks)
    }
}
