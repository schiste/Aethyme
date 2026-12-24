//! The resource pressure report.

use super::*;

impl Broker {
    /// Read-only diagnostics for explicit requests and final admission refusal.
    /// Never called by routine status, successful acquisition or wait retries.
    pub(crate) fn resource_pressure_report(
        &self,
    ) -> Result<crate::resource_pressure::Report, BrokerOpError> {
        self.resource_pressure_report_with(None)
    }

    /// As [`Self::resource_pressure_report`], optionally planning (or, with
    /// `apply`, performing) the reclaim of idle agents' MCP server trees.
    pub(crate) fn resource_pressure_report_with(
        &self,
        reclaim: Option<crate::mcp_processes::ReclaimOptions>,
    ) -> Result<crate::resource_pressure::Report, BrokerOpError> {
        let sessions = self.store.live_sessions()?;
        let count = sessions.len();
        if count > crate::resource_pressure::SESSION_LIMIT {
            let mut report = crate::resource_pressure::Report::over_budget(count);
            report.attach_mcp_without_broker_evidence();
            report.preparation_rotation_recovery = self.preparation_rotation_recoveries();
            return Ok(report);
        }
        let now = now_ms();
        let mut owners = Vec::new();
        for session in sessions {
            let (inactive, idle_ms) = crate::resource_pressure::activity(
                session.status,
                session.last_activity_at,
                worktree_activity_ms(&self.main_root, &session),
                now,
            );
            owners.push(crate::resource_pressure::Owner {
                session_id: session.id,
                inactive,
                idle_ms,
                holder: crate::session_holder::recorded_holder(&self.store, session.id)?,
            });
        }
        let mut report = crate::resource_pressure::Report::capture(owners, reclaim);
        report.preparation_rotation_recovery = self.preparation_rotation_recoveries();
        Ok(report)
    }
}
