//! The branch and cohort an archive guard expects.

use super::*;

impl<'a> CleanupArchiveGuard<'a> {
    pub(super) fn preserves_branch(self, session: &Session) -> bool {
        self.is_retirement()
            && (session.origin == SessionOrigin::Adopted
                || self.plan().branch_tip.as_deref() != Some(self.plan().head.as_str())
                || self.plan().checkout_branch_ref.as_deref()
                    != Some(self.plan().branch_ref.as_str()))
    }

    pub(super) fn expected_cohort(
        self,
    ) -> Option<&'a crate::auto_cleanup::ClosedArtifactCheckoutCohort> {
        match self {
            Self::Retirement {
                expected_cohort, ..
            } => expected_cohort,
            Self::LegacySpawned { .. } => None,
        }
    }
}
