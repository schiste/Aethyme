//! Reading an execution profile.

use super::*;

impl ExecutionProfile {
    pub(crate) fn digest(&self) -> Option<&str> {
        self.digest.as_deref()
    }

    /// Whether every profile subprocess either completed its owned-group
    /// cleanup or was confirmed not to have spawned. An unavailable profile
    /// may still be quiescent; an uncertain probe retains the checkout marker
    /// and prevents gate dispatch.
    pub(crate) fn writers_quiescent(&self) -> bool {
        self.writers_quiescent
    }

    pub(crate) fn provenance(&self) -> GateCacheProvenance {
        GateCacheProvenance {
            execution_profile_digest: self.digest.clone(),
            profile_scope: EXECUTION_PROFILE_SCOPE.to_string(),
        }
    }
}
