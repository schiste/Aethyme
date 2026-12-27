//! Keys and members of a request.

use super::*;

impl ResolutionRequest {
    /// The decision's allowance key.
    pub fn decision_key(&self) -> String {
        self.decision.key()
    }

    /// Canonical decision fields used by the durable managed-attempt ledger.
    pub(crate) fn managed_decision_fields(&self) -> (String, &'static str, String, String) {
        (
            self.decision.key(),
            self.decision.kind,
            join_set(&self.decision.members),
            join_set(&self.decision.paths),
        )
    }

    /// The contributions the resolver decides between: for a conflict, those
    /// applied up to and including the conflicting step that touch a
    /// conflicting path; for failed checks, every contribution.
    pub fn members(&self) -> &[GroupMember] {
        &self.members
    }

    /// Every selected contribution used to define the decision allowance.
    pub fn decision_members(&self) -> &[GroupMember] {
        &self.decision_members
    }
}
