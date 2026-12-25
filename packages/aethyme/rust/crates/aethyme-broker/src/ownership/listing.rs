//! Listing open claims with their holders.

use super::*;

impl Broker {
    /// Every open claim, with liveness derived without persisting transitions.
    ///
    /// Ownership listing is observational even when the broker itself was
    /// opened with a writable store. Use this path for snapshots and commands
    /// that only report the current claim view.
    pub fn ownership_claims_snapshot(&self) -> Result<Vec<OwnershipClaimView>, BrokerOpError> {
        let now = crate::clock::epoch_ms();
        let agents = self.agents_snapshot(now)?;
        self.ownership_claim_views(&agents, now)
    }

    /// Every open claim, with its holder's liveness, after mutable liveness
    /// reconciliation. Claim admission uses this path before changing claims.
    pub fn ownership_claims(&mut self) -> Result<Vec<OwnershipClaimView>, BrokerOpError> {
        let now = crate::clock::epoch_ms();
        let agents = self.agents(now)?;
        self.ownership_claim_views(&agents, now)
    }

    pub(crate) fn ownership_claim_views(
        &self,
        agents: &[AgentView],
        now_ms: i64,
    ) -> Result<Vec<OwnershipClaimView>, BrokerOpError> {
        let mut views = Vec::new();
        for claim in self.store_ref().active_ownership_claims()? {
            let agent = agents
                .iter()
                .find(|agent| agent.session.id == claim.session_id);
            let session = match agent {
                Some(agent) => agent.session.clone(),
                None => self.store_ref().session(claim.session_id)?,
            };
            let holder_status = agent.map_or(session.status, |agent| agent.derived_status);
            if holder_status == SessionStatus::Exited {
                // Mutable liveness reconciliation persists this state before
                // listing claims. A snapshot must reach the same active view
                // without writing it back to the session row.
                continue;
            }
            let activity_at = agent.map_or(session.last_activity_at, |agent| agent.activity_at);
            let (last_operation_at, last_operation_reason) = self
                .store_ref()
                .latest_coordinated_operation(claim.session_id)?
                .map_or((None, None), |(at, reason)| (Some(at), reason));
            let last_active_at = last_operation_at.unwrap_or(0).max(activity_at);
            let working = holder_status == SessionStatus::Active
                || last_operation_at
                    .is_some_and(|at| now_ms.saturating_sub(at) <= crate::broker::IDLE_AFTER_MS);
            views.push(OwnershipClaimView {
                claim,
                holder_status,
                holder_agent: session.agent_identity,
                holder_short_name: session.short_name,
                last_active_at,
                last_operation_at,
                last_operation_reason,
                working,
            });
        }
        Ok(views)
    }
}
