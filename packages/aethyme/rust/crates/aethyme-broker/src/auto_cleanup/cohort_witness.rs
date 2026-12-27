//! The ownership witnesses a cohort carries.

use super::*;

impl ClosedArtifactCheckoutCohort {
    /// Whether `session_id` worked in this live checkout: a cohort member, or
    /// a predecessor `--replace-stale` handed it over from.
    pub(crate) fn worked_in_live_checkout(&self, session_id: i64) -> bool {
        self.sessions.iter().any(|session| session.id == session_id)
            || self.handed_over_predecessors.contains(&session_id)
    }

    /// The saved spawn witness of a cleaned predecessor proven removed before
    /// this checkout instance. Its markers named that old checkout object.
    pub(crate) fn retired_predecessor_witness(
        &self,
        session_id: i64,
    ) -> Option<&crate::events::SpawnedWorktreeInstanceWitness> {
        self.retired_predecessors
            .iter()
            .find(|session| session.id == session_id)
            .and_then(|session| session.spawned_instance_witness.as_ref())
    }

    /// The re-proof this cohort's ownership needed, if the saved witness did
    /// not match exactly.
    pub(crate) fn ownership_reproof(&self) -> Option<&'static str> {
        self.ownership_reproof
    }

    pub(crate) fn owner_witness(&self) -> Option<&crate::events::SpawnedWorktreeInstanceWitness> {
        self.sessions
            .iter()
            .find(|session| session.id == self.owner_session_id)
            .and_then(|session| session.spawned_instance_witness.as_ref())
    }
}
