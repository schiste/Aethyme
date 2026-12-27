//! Whether a holder moved on or a follow-up protects the session.

use super::*;

impl Broker {
    /// The newer session a live holder was bound to after `activity_at`, when
    /// it has moved on from `session_id`; `None` when this is still its
    /// latest session, the binding cannot be read, or it is a shared agent
    /// service (whose binding names no single task). Database only.
    pub(in super::super) fn holder_moved_on(
        &self,
        session_id: i64,
        holder_event: &crate::Event,
        activity_at: i64,
    ) -> Result<Option<i64>, BrokerError> {
        let Some(agent) = holder_event.payload_json.as_deref().and_then(|payload| {
            serde_json::from_str::<crate::session_holder::AgentProcess>(payload).ok()
        }) else {
            return Ok(None);
        };
        if crate::session_holder::is_shared_agent_service(&agent.command) {
            return Ok(None);
        }
        self.store_ref().newer_holder_binding_elsewhere(
            session_id,
            holder_event.id,
            activity_at,
            agent.pid,
            &agent.started,
        )
    }

    /// When the live holder moved on from `session_id` (see
    /// [`Self::holder_moved_on`]): the time it was first bound to another
    /// session after `activity_at`. `None` when it has not moved on.
    pub(in super::super) fn holder_moved_on_since(
        &self,
        session_id: i64,
        holder_event: &crate::Event,
        activity_at: i64,
    ) -> Result<Option<i64>, BrokerError> {
        let Some(agent) = holder_event.payload_json.as_deref().and_then(|payload| {
            serde_json::from_str::<crate::session_holder::AgentProcess>(payload).ok()
        }) else {
            return Ok(None);
        };
        if crate::session_holder::is_shared_agent_service(&agent.command) {
            return Ok(None);
        }
        self.store_ref().first_holder_binding_elsewhere_ts(
            session_id,
            holder_event.id,
            activity_at,
            agent.pid,
            &agent.started,
        )
    }

    /// A whitespace-free fingerprint of the session's recorded pull requests
    /// and their merge times, or `unknown` when they cannot be read.
    pub(super) fn pull_request_fingerprint(&self, session_id: i64) -> String {
        crate::session_auto_close::PullRequestMerges::read(self.store_ref(), session_id)
            .map_or_else(|| "unknown".to_string(), |merges| merges.fingerprint())
    }

    /// Whether a follow-up task (its latest `session.reused` event, or the
    /// creation of an adopted follow-up on a checkout the broker spawned)
    /// started less than the longer of `session_landed_after_hours` and
    /// `session_abandoned_after_hours` ago.
    pub(super) fn follow_up_protected(
        &self,
        session: &crate::Session,
        follow_up_on_spawned_checkout: bool,
    ) -> Result<bool, LandedSessionDecline> {
        let follow_up_at = if follow_up_on_spawned_checkout {
            Some(session.created_at)
        } else {
            self.store_ref()
                .session_last_reused_at(session.id)
                .map_err(|_| LandedSessionDecline::LandingUnknown)?
        };
        let Some(follow_up_at) = follow_up_at else {
            return Ok(false);
        };
        let policy = crate::load_retention_policy(self.main_root())
            .map_err(|_| LandedSessionDecline::PolicyUnavailable)?;
        let window_ms = i64::from(
            policy
                .session_landed_after_hours
                .max(policy.session_abandoned_after_hours),
        ) * 3_600_000;
        Ok(crate::clock::epoch_ms().saturating_sub(follow_up_at) < window_ms)
    }
}
