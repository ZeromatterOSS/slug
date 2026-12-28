use super::*;

/// Scratch for repeated left-biased unions of complete observation epochs.
/// Every batch is checked against all earlier facts before any changes. The
/// shared prefix keeps its original owners and growth is sorted at publication.
#[doc(hidden)]
pub struct PathObservationAccumulator {
    base: PathObservationEpoch,
    additions: SmallMap<PathObservationDemand, Arc<PathObservationResult>>,
}

impl Default for PathObservationAccumulator {
    fn default() -> Self {
        Self::from(PathObservationEpoch::empty())
    }
}

impl From<PathObservationEpoch> for PathObservationAccumulator {
    fn from(base: PathObservationEpoch) -> Self {
        Self {
            base,
            additions: SmallMap::new(),
        }
    }
}

impl PathObservationAccumulator {
    pub fn merge(
        &mut self,
        incoming: &PathObservationEpoch,
    ) -> Result<(), PathObservationEpochError> {
        let base = &self.base.observations;
        let len = base.len() + self.additions.len();
        let plan = if self.additions.is_empty() {
            self.base.union_plan(incoming)?
        } else {
            plan_union(len, incoming, |demand| {
                self.additions
                    .get_full_hashed(demand)
                    .map(|(_, demand, result)| (demand, result))
                    .or_else(|| base.get_key_value(demand.into_key()))
            })?
        };
        match plan {
            UnionPlan::Left => {}
            UnionPlan::Right => {
                self.base = incoming.dupe();
                self.additions = SmallMap::new();
            }
            UnionPlan::Growth { capacity } => {
                self.additions.reserve(capacity - len);
                for (demand, result) in incoming.observations.iter_hashed() {
                    if !base.contains_key(demand.into_key())
                        && !self.additions.contains_key_hashed(demand)
                    {
                        self.additions
                            .insert_hashed_unique_unchecked(demand.cloned(), result.dupe());
                    }
                }
                debug_assert_eq!(base.len() + self.additions.len(), capacity);
            }
        }
        Ok(())
    }

    pub fn finish(mut self) -> PathObservationEpoch {
        if !self.additions.is_empty() {
            let added = PathObservationEpoch {
                observations: Arc::new(SortedMap::from(self.additions)),
            };
            self.base
                .try_union_assign(&added)
                .expect("disjoint observation additions agree");
        }
        self.base
    }
}
