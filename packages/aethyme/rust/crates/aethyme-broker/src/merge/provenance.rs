//! The inputs that decide commit provenance, and when a plan may be reused.

use super::*;

impl SubmissionCommitOwnership {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SessionOwned => "session_owned",
            Self::InheritedFromRecordedBaseline => "inherited_from_recorded_baseline",
            Self::Ambiguous => "ambiguous",
        }
    }
}

impl SubmissionPlanInputs {
    pub(super) fn new(
        session: &crate::types::Session,
        session_head: &str,
        integration_head: &str,
    ) -> Self {
        Self {
            session_id: session.id,
            session_head: session_head.to_string(),
            integration_head: integration_head.to_string(),
            accepted_session_head: session.accepted_session_head.clone(),
            diff_base: session.diff_base.clone(),
            adoption_base: session.adoption_base.clone(),
        }
    }
}

impl PreparedSubmissionPlan {
    pub(super) fn new(
        session: &crate::types::Session,
        session_head: &str,
        integration_head: &str,
        plan: SubmissionPlan,
    ) -> Self {
        Self {
            inputs: SubmissionPlanInputs::new(session, session_head, integration_head),
            plan,
        }
    }

    pub(super) fn matches(
        &self,
        entry: &MergeQueueEntry,
        session: &crate::types::Session,
        session_head: &str,
        integration_head: &str,
    ) -> bool {
        entry.session_id == self.inputs.session_id
            && entry.head_commit == self.inputs.session_head
            && entry.base_commit == self.inputs.integration_head
            && self.inputs == SubmissionPlanInputs::new(session, session_head, integration_head)
    }
}
