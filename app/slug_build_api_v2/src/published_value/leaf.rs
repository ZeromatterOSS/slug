//! Closed leaf values stored directly in the published row.
use compact_str::CompactString;

use super::*;
use crate::AnalysisValue;
use crate::AnalysisValueKind;
use crate::RetainedRunfiles;
use crate::analysis_value::PublicationEqState;

#[derive(Debug, Clone, allocative::Allocative)]
pub struct PublishedLeaf(Leaf);

#[derive(Debug, Clone, allocative::Allocative)]
enum Leaf {
    None,
    Boolean(bool),
    String(CompactString),
    EmptyRunfiles(RunfilesOccurrence),
}

/// Closed scalar inputs that can be installed during row reservation.
pub enum PublishedScalar<'a> {
    None,
    Boolean(bool),
    String(&'a str),
}

impl PublishedScalar<'_> {
    pub(super) fn bytes(&self) -> usize {
        match self {
            Self::String(text) => text.len(),
            Self::None | Self::Boolean(_) => 0,
        }
    }

    pub(super) fn into_node(self) -> PublishedNode {
        PublishedNode::Leaf(PublishedLeaf(match self {
            Self::None => Leaf::None,
            Self::Boolean(value) => Leaf::Boolean(value),
            Self::String(text) => Leaf::String(text.into()),
        }))
    }
}

impl PublishedValueArenaBuilder {
    pub fn none_leaf(&mut self) -> Result<PublishedNode, PublishedValueError> {
        self.charge_visit()?;
        Ok(PublishedScalar::None.into_node())
    }

    pub fn boolean_leaf(&mut self, value: bool) -> Result<PublishedNode, PublishedValueError> {
        self.charge_visit()?;
        Ok(PublishedScalar::Boolean(value).into_node())
    }

    pub fn string_leaf(&mut self, value: &str) -> Result<PublishedNode, PublishedValueError> {
        self.charge_visit()?;
        self.charge_bytes(value.len())?;
        Ok(PublishedScalar::String(value).into_node())
    }

    pub fn empty_runfiles_leaf(
        &mut self,
        runfiles: &RetainedRunfiles,
        occurrence: &RunfilesOccurrence,
    ) -> Result<Option<PublishedNode>, PublishedValueError> {
        self.charge_visit()?;
        if !runfiles.shares_canonical_empty() {
            return Ok(None);
        }
        Ok(Some(PublishedNode::Leaf(PublishedLeaf(
            Leaf::EmptyRunfiles(occurrence.clone()),
        ))))
    }
}

impl PublishedLeaf {
    pub(super) fn fixed_descriptor_tag(&self) -> Option<u8> {
        match self.0 {
            Leaf::None => Some(0),
            Leaf::Boolean(false) => Some(1),
            Leaf::Boolean(true) => Some(2),
            _ => None,
        }
    }

    pub(super) const NONE: Self = Self(Leaf::None);
    pub(super) const FALSE: Self = Self(Leaf::Boolean(false));
    pub(super) const TRUE: Self = Self(Leaf::Boolean(true));

    pub(super) fn literal(&self) -> Option<&CompactString> {
        match &self.0 {
            Leaf::String(value) => Some(value),
            _ => None,
        }
    }

    #[doc(hidden)]
    pub fn scalar(&self) -> Option<PublishedScalar<'_>> {
        match &self.0 {
            Leaf::None => Some(PublishedScalar::None),
            Leaf::Boolean(value) => Some(PublishedScalar::Boolean(*value)),
            Leaf::String(value) => Some(PublishedScalar::String(value.as_str())),
            Leaf::EmptyRunfiles(_) => None,
        }
    }

    pub fn project(&self) -> AnalysisValue {
        match &self.0 {
            Leaf::None => AnalysisValue::none(),
            Leaf::Boolean(value) => AnalysisValue::boolean(*value),
            Leaf::String(value) => AnalysisValue::string(value.clone()),
            Leaf::EmptyRunfiles(occurrence) => {
                AnalysisValue::from_runfiles(RunfilesValue::canonical_empty(occurrence.clone()))
            }
        }
    }

    pub fn projection_bytes(&self) -> usize {
        match &self.0 {
            Leaf::String(value) => value.len(),
            _ => 0,
        }
    }

    pub(super) fn value_type(&self) -> AnalysisValueType {
        match self.0 {
            Leaf::None => AnalysisValueType::None,
            Leaf::Boolean(_) => AnalysisValueType::Boolean,
            Leaf::String(_) => AnalysisValueType::String,
            Leaf::EmptyRunfiles(_) => AnalysisValueType::Runfiles,
        }
    }

    pub(super) fn ordinary_depth(&self) -> usize {
        if matches!(self.0, Leaf::EmptyRunfiles(_)) {
            2
        } else {
            0
        }
    }

    pub(super) fn projected_matches(&self, other: &AnalysisValue) -> bool {
        match (&self.0, other.kind()) {
            (Leaf::None, AnalysisValueKind::None) => true,
            (Leaf::Boolean(a), AnalysisValueKind::Boolean(b)) => *a == b,
            (Leaf::String(a), AnalysisValueKind::String(b)) => a == b,
            (Leaf::EmptyRunfiles(a), AnalysisValueKind::Runfiles(b)) => {
                a == b.occurrence() && b.uses_canonical_empty()
            }
            _ => false,
        }
    }

    pub(super) fn publication_eq(&self, other: &Self, state: &mut PublicationEqState) -> bool {
        match (&self.0, &other.0) {
            (Leaf::None, Leaf::None) => true,
            (Leaf::Boolean(a), Leaf::Boolean(b)) => a == b,
            (Leaf::String(a), Leaf::String(b)) => a == b,
            (Leaf::EmptyRunfiles(a), Leaf::EmptyRunfiles(b)) => {
                state.enter_runfiles_wrapper_pair(a.pointer(), b.pointer())
                    && RetainedRunfiles::canonical_empty()
                        .publication_eq_with(RetainedRunfiles::canonical_empty(), state)
            }
            _ => false,
        }
    }

    pub(super) fn native_eq(
        &self,
        other: &AnalysisValue,
        state: &mut PublicationEqState,
        leaf_on_left: bool,
    ) -> bool {
        match (&self.0, other.kind()) {
            (Leaf::EmptyRunfiles(occurrence), AnalysisValueKind::Runfiles(other)) => {
                let leaf = RunfilesValue::canonical_empty(occurrence.clone());
                if leaf_on_left {
                    leaf.publication_eq_with(other, state)
                } else {
                    other.publication_eq_with(&leaf, state)
                }
            }
            _ => self.projected_matches(other),
        }
    }
}
