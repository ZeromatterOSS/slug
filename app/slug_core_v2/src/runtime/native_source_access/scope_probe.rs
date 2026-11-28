use std::sync::Arc;
use std::time::Instant;

use super::NativeActionChainInputs;
use super::SourceServiceScope;
use crate::runtime::dice::source_service::SourceServiceError;

/// A read-only witness of the original command scope for native integration tests.
pub struct NativeSourceScopeIntegrationTestProbe(Arc<SourceServiceScope>);

impl NativeSourceScopeIntegrationTestProbe {
    pub fn work_deadline(&self) -> Instant {
        self.0.work_deadline()
    }

    pub fn cleanup_deadline(&self) -> Instant {
        self.0.cleanup_deadline()
    }

    pub fn work_deadline_was_first_error(&self) -> bool {
        self.0.first_error() == Some(SourceServiceError::WorkDeadline)
    }
}

impl NativeActionChainInputs {
    pub fn source_scope_probe_for_integration_test(
        &self,
    ) -> Option<NativeSourceScopeIntegrationTestProbe> {
        self.access
            .0
            .scope
            .clone()
            .map(NativeSourceScopeIntegrationTestProbe)
    }
}
