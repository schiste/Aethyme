//! Reading the parts of a closed-checkout cohort.

use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ClosedArtifactCheckoutCohortResolution {
    Available(ClosedArtifactCheckoutCohort),
    Unavailable(ClosedArtifactCheckoutCohortUnavailableReason),
}

impl ClosedArtifactCheckoutCohort {
    pub(crate) fn owner_session_id(&self) -> i64 {
        self.owner_session_id
    }

    pub(crate) fn alias_refresh_generation(&self) -> i64 {
        self.alias_refresh_generation
    }

    pub(crate) fn worktree(&self) -> &Path {
        &self.worktree
    }

    pub(crate) fn session_ids(&self) -> Vec<i64> {
        self.sessions.iter().map(|session| session.id).collect()
    }
}
