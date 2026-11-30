//! A native constraint value and its observed setting default.
use std::sync::Arc;

use allocative::Allocative;
use dupe::Dupe;
use slug_identity_v2::CanonicalLabel;

#[derive(Debug, Clone, Dupe, Eq, PartialEq, Allocative)]
pub struct ConstraintValueInfo(Arc<ConstraintValueData>);

#[derive(Debug, Eq, PartialEq, Allocative)]
pub(crate) struct ConstraintValueData {
    value: CanonicalLabel,
    setting: CanonicalLabel,
    default: Option<Arc<CanonicalLabel>>,
}

impl ConstraintValueInfo {
    pub fn new(
        value: CanonicalLabel,
        setting: CanonicalLabel,
        default: Option<Arc<CanonicalLabel>>,
    ) -> Self {
        Self(Arc::new(ConstraintValueData {
            value,
            setting,
            default,
        }))
    }

    pub fn value(&self) -> &CanonicalLabel {
        &self.0.value
    }

    pub fn setting(&self) -> &CanonicalLabel {
        &self.0.setting
    }

    pub fn default_value(&self) -> Option<&CanonicalLabel> {
        self.0.default.as_deref()
    }
}
